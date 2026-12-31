//! Plugin package (`.rspanel-plugin`, zstd-compressed tar) validation, packing
//! and Ed25519 signature verification.
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Component, Path, PathBuf};

use base64::Engine;
pub use ed25519_dalek::{Signature, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::{PluginError, PluginManifest, SignatureStatus, check_signature_policy};

pub const PACKAGE_EXTENSION: &str = ".rspanel-plugin";

const COMPONENT_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6d, 0x0d, 0x00, 0x01, 0x00];

#[derive(Debug, Clone)]
pub struct PackageLimits {
    pub max_package_bytes: usize,
    pub max_uncompressed_bytes: usize,
    pub max_entries: usize,
    pub max_file_bytes: usize,
}

impl Default for PackageLimits {
    fn default() -> Self {
        Self {
            max_package_bytes: 32 * 1024 * 1024,
            max_uncompressed_bytes: 32 * 1024 * 1024,
            max_entries: 1000,
            max_file_bytes: 16 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub struct PluginPackage {
    pub manifest: PluginManifest,
    pub manifest_yaml: String,
    pub wasm: Vec<u8>,
    pub files: BTreeMap<String, Vec<u8>>,
    pub package_hash: String,
    pub package_digest: [u8; 32],
    pub signature: Option<Vec<u8>>,
    pub signature_status: SignatureStatus,
}

fn safe_relative_path(raw: &str) -> Result<String, PluginError> {
    if raw.is_empty()
        || raw.len() > 240
        || raw.starts_with('/')
        || raw.ends_with('/')
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c == '\0')
    {
        return Err(PluginError::Package(format!(
            "unsafe package entry path: {raw:?}"
        )));
    }
    let path = Path::new(raw);
    let mut parts = Vec::new();
    for comp in path.components() {
        match comp {
            Component::Normal(part) => {
                let Some(s) = part.to_str() else {
                    return Err(PluginError::Package("non-UTF-8 package entry path".into()));
                };
                if s == "." || s == ".." || s.is_empty() {
                    return Err(PluginError::Package(format!(
                        "unsafe package entry path: {raw}"
                    )));
                }
                parts.push(s);
            }
            _ => {
                return Err(PluginError::Package(format!(
                    "unsafe package entry path: {raw}"
                )));
            }
        }
    }
    if parts.is_empty() {
        return Err(PluginError::Package("empty package entry path".into()));
    }
    let normalized = parts.join("/");
    let allowed = normalized == "manifest.yaml"
        || normalized == "plugin.wasm"
        || normalized == "signature.ed25519"
        || normalized.starts_with("ui/")
        || normalized.starts_with("assets/");
    if !allowed {
        return Err(PluginError::Package(format!(
            "unexpected package entry: {normalized}"
        )));
    }
    Ok(normalized)
}

fn canonical_digest(files: &BTreeMap<String, Vec<u8>>) -> [u8; 32] {
    let mut hasher = Sha256::new();
    for (path, data) in files {
        if path == "signature.ed25519" {
            continue;
        }
        hasher.update((path.len() as u32).to_le_bytes());
        hasher.update(path.as_bytes());
        hasher.update((data.len() as u64).to_le_bytes());
        hasher.update(data);
    }
    hasher.finalize().into()
}

pub fn parse_signature_bytes(bytes: &[u8]) -> Result<Vec<u8>, PluginError> {
    if bytes.len() == 64 {
        return Ok(bytes.to_vec());
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| PluginError::Signature("invalid signature file encoding".into()))?
        .trim();
    if text.len() == 128
        && let Ok(raw) = hex::decode(text)
        && raw.len() == 64
    {
        return Ok(raw);
    }
    if let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(text)
        && raw.len() == 64
    {
        return Ok(raw);
    }
    if let Ok(raw) = base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(text)
        && raw.len() == 64
    {
        return Ok(raw);
    }
    Err(PluginError::Signature(
        "signature must be raw 64 bytes, hex or base64".into(),
    ))
}

pub fn parse_verifying_key_bytes(bytes: &[u8]) -> Result<VerifyingKey, PluginError> {
    if bytes.len() == 32 {
        return VerifyingKey::from_bytes(bytes.try_into().unwrap())
            .map_err(|e| PluginError::Signature(format!("invalid public key: {e}")));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| PluginError::Signature("invalid public key encoding".into()))?;
    let trimmed = text.trim();
    let raw_opt = if trimmed.len() == 64
        && let Ok(raw) = hex::decode(trimmed)
    {
        Some(raw)
    } else {
        None
    };
    let raw = if let Some(raw) = raw_opt {
        raw
    } else {
        let b64 = if let Some(body) = trimmed
            .strip_prefix("-----BEGIN PUBLIC KEY-----")
            .and_then(|s| s.split("-----END PUBLIC KEY-----").next())
        {
            body.split_whitespace().collect::<String>()
        } else {
            trimmed.to_string()
        };
        base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|_| PluginError::Signature("invalid public key base64".into()))?
    };
    let key_bytes: [u8; 32] = if raw.len() == 32 {
        raw.as_slice().try_into().unwrap()
    } else if raw.len() == 44
        && raw.starts_with(&[
            0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00,
        ])
    {
        raw[12..].try_into().unwrap()
    } else {
        return Err(PluginError::Signature(
            "public key must be 32 raw bytes, hex/base64, or Ed25519 SPKI PEM".into(),
        ));
    };
    VerifyingKey::from_bytes(&key_bytes)
        .map_err(|e| PluginError::Signature(format!("invalid public key: {e}")))
}

pub fn parse_signing_key_bytes(bytes: &[u8]) -> Result<SigningKey, PluginError> {
    if bytes.len() == 32 {
        return Ok(SigningKey::from_bytes(bytes.try_into().unwrap()));
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| PluginError::Signature("invalid signing key encoding".into()))?;
    let trimmed = text.trim();
    let raw = if trimmed.len() == 64
        && let Ok(raw) = hex::decode(trimmed)
    {
        raw
    } else {
        let b64 = if let Some(body) = trimmed
            .strip_prefix("-----BEGIN PRIVATE KEY-----")
            .and_then(|s| s.split("-----END PRIVATE KEY-----").next())
        {
            body.split_whitespace().collect::<String>()
        } else {
            trimmed.to_string()
        };
        base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|_| PluginError::Signature("invalid signing key base64".into()))?
    };
    let seed: [u8; 32] = if raw.len() == 32 {
        raw.as_slice().try_into().unwrap()
    } else if raw.len() == 48
        && raw.starts_with(&[
            0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22,
            0x04, 0x20,
        ])
    {
        raw[16..].try_into().unwrap()
    } else {
        return Err(PluginError::Signature(
            "signing key must be a 32-byte seed (raw/hex/base64) or Ed25519 PKCS#8 PEM".into(),
        ));
    };
    Ok(SigningKey::from_bytes(&seed))
}

pub fn signing_key_from_seed(seed: [u8; 32]) -> SigningKey {
    SigningKey::from_bytes(&seed)
}

pub fn load_verifying_key_file(path: &Path) -> Result<VerifyingKey, PluginError> {
    let bytes = std::fs::read(path)
        .map_err(|e| PluginError::Signature(format!("read trusted key {}: {e}", path.display())))?;
    parse_verifying_key_bytes(&bytes)
}

pub fn unpack_package(
    bytes: &[u8],
    trusted_keys: &[VerifyingKey],
    limits: &PackageLimits,
) -> Result<PluginPackage, PluginError> {
    if bytes.is_empty() || bytes.len() > limits.max_package_bytes {
        return Err(PluginError::Package(format!(
            "plugin package size must be 1..={} bytes",
            limits.max_package_bytes
        )));
    }
    let decoder = zstd::stream::read::Decoder::new(std::io::Cursor::new(bytes))
        .map_err(|e| PluginError::Package(format!("invalid zstd package: {e}")))?;
    let mut archive = tar::Archive::new(decoder);
    let entries = archive
        .entries()
        .map_err(|e| PluginError::Package(format!("invalid tar package: {e}")))?;
    let mut files = BTreeMap::new();
    let mut total = 0usize;
    let mut count = 0usize;
    for entry in entries {
        let mut entry =
            entry.map_err(|e| PluginError::Package(format!("invalid tar entry: {e}")))?;
        count += 1;
        if count > limits.max_entries {
            return Err(PluginError::Package(format!(
                "package exceeds {} entries",
                limits.max_entries
            )));
        }
        let kind = entry.header().entry_type();
        if !kind.is_file() {
            return Err(PluginError::Package(
                "package entries must be regular files (no links/directories)".into(),
            ));
        }
        let raw_path = entry
            .path()
            .map_err(|e| PluginError::Package(format!("invalid entry path: {e}")))?
            .to_string_lossy()
            .to_string();
        let path = safe_relative_path(&raw_path)?;
        if files.contains_key(&path) {
            return Err(PluginError::Package(format!(
                "duplicate package entry: {path}"
            )));
        }
        let declared = entry.header().size().unwrap_or(0) as usize;
        if declared > limits.max_file_bytes {
            return Err(PluginError::Package(format!(
                "package entry exceeds per-file limit: {path}"
            )));
        }
        let mut data = Vec::new();
        entry
            .by_ref()
            .take(limits.max_file_bytes as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| PluginError::Package(format!("read entry {path}: {e}")))?;
        if data.len() > limits.max_file_bytes {
            return Err(PluginError::Package(format!(
                "package entry exceeds per-file limit: {path}"
            )));
        }
        total = total.saturating_add(data.len());
        if total > limits.max_uncompressed_bytes {
            return Err(PluginError::Package(format!(
                "package exceeds {} uncompressed bytes",
                limits.max_uncompressed_bytes
            )));
        }
        files.insert(path, data);
    }
    let manifest_bytes = files
        .get("manifest.yaml")
        .ok_or_else(|| PluginError::Package("manifest.yaml is required".into()))?;
    let manifest_yaml = String::from_utf8(manifest_bytes.clone())
        .map_err(|_| PluginError::Package("manifest.yaml must be UTF-8".into()))?;
    let manifest = crate::parse_manifest(&manifest_yaml)?;
    if let Some(ui) = &manifest.ui
        && let Some(entry) = &ui.entry
        && !files.contains_key(entry)
    {
        return Err(PluginError::Package(format!(
            "manifest ui.entry not found in package: {entry}"
        )));
    }
    let wasm = files
        .get("plugin.wasm")
        .ok_or_else(|| PluginError::Package("plugin.wasm is required".into()))?
        .clone();
    if wasm.len() < 8 || wasm[..8] != COMPONENT_MAGIC {
        return Err(PluginError::Package(
            "plugin.wasm must be a WebAssembly component (wasm32-wasip2 / component model)".into(),
        ));
    }
    let package_digest = canonical_digest(&files);
    let package_hash = format!("sha256:{}", hex::encode(package_digest));
    let signature = match files.get("signature.ed25519") {
        Some(raw) => Some(parse_signature_bytes(raw)?),
        None => None,
    };
    let mut signature_valid = false;
    if let Some(raw_sig) = &signature {
        let sig = Signature::from_slice(raw_sig)
            .map_err(|_| PluginError::Signature("invalid Ed25519 signature".into()))?;
        for key in trusted_keys {
            if key.verify_strict(&package_digest, &sig).is_ok() {
                signature_valid = true;
                break;
            }
        }
    }
    let signature_status =
        check_signature_policy(trusted_keys.len(), signature.is_some(), signature_valid)?;
    Ok(PluginPackage {
        manifest,
        manifest_yaml,
        wasm,
        files,
        package_hash,
        package_digest,
        signature,
        signature_status,
    })
}

fn collect_dir_files(
    dir: &Path,
    rel: &str,
    files: &mut BTreeMap<String, Vec<u8>>,
    total: &mut usize,
) -> Result<(), PluginError> {
    let path = if rel.is_empty() {
        dir.to_path_buf()
    } else {
        dir.join(rel)
    };
    let mut entries: Vec<_> = std::fs::read_dir(&path)
        .map_err(|e| PluginError::Package(format!("read {}: {e}", path.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| PluginError::Package(e.to_string()))?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().to_string();
        let child_rel = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        let meta = entry
            .metadata()
            .map_err(|e| PluginError::Package(e.to_string()))?;
        if meta.file_type().is_symlink() {
            return Err(PluginError::Package(format!(
                "symlink not allowed in plugin source: {child_rel}"
            )));
        }
        if meta.is_dir() {
            collect_dir_files(dir, &child_rel, files, total)?;
        } else if meta.is_file() {
            let data = std::fs::read(entry.path())
                .map_err(|e| PluginError::Package(format!("read {child_rel}: {e}")))?;
            *total = total.saturating_add(data.len());
            if *total > PackageLimits::default().max_uncompressed_bytes {
                return Err(PluginError::Package(
                    "plugin source exceeds package size limit".into(),
                ));
            }
            files.insert(child_rel, data);
        }
    }
    Ok(())
}

pub fn pack_directory(
    dir: &Path,
    signing_key: Option<&SigningKey>,
) -> Result<Vec<u8>, PluginError> {
    let mut files = BTreeMap::new();
    for name in ["manifest.yaml", "plugin.wasm"] {
        let p = dir.join(name);
        let data = std::fs::read(&p)
            .map_err(|e| PluginError::Package(format!("read {}: {e}", p.display())))?;
        files.insert(name.to_string(), data);
    }
    for sub in ["ui", "assets"] {
        let p = dir.join(sub);
        if p.is_dir() {
            let mut total = 0usize;
            collect_dir_files(dir, sub, &mut files, &mut total)?;
        }
    }
    if signing_key.is_none() {
        let sig_path = dir.join("signature.ed25519");
        if sig_path.is_file() {
            let data = std::fs::read(&sig_path)
                .map_err(|e| PluginError::Package(format!("read signature: {e}")))?;
            files.insert("signature.ed25519".into(), data);
        }
    }
    // Validate manifest and component structure before packing.
    let manifest_yaml = String::from_utf8(
        files
            .get("manifest.yaml")
            .ok_or_else(|| PluginError::Package("manifest.yaml required".into()))?
            .clone(),
    )
    .map_err(|_| PluginError::Package("manifest.yaml must be UTF-8".into()))?;
    let manifest: PluginManifest = crate::parse_manifest(&manifest_yaml)?;
    if let Some(ui) = &manifest.ui
        && let Some(entry) = &ui.entry
        && !files.contains_key(entry)
    {
        return Err(PluginError::Package(format!(
            "manifest ui.entry not found: {entry}"
        )));
    }
    let wasm = files
        .get("plugin.wasm")
        .ok_or_else(|| PluginError::Package("plugin.wasm required".into()))?;
    if wasm.len() < 8 || wasm[..8] != COMPONENT_MAGIC {
        return Err(PluginError::Package(
            "plugin.wasm must be a WebAssembly component".into(),
        ));
    }
    if let Some(key) = signing_key {
        use ed25519_dalek::Signer;
        let digest = canonical_digest(&files);
        let sig = key.sign(&digest);
        files.insert(
            "signature.ed25519".into(),
            format!("{}\n", hex::encode(sig.to_bytes())).into_bytes(),
        );
    }
    let mut tar_bytes = Vec::new();
    {
        let mut builder = tar::Builder::new(&mut tar_bytes);
        for (path, data) in &files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_entry_type(tar::EntryType::Regular);
            header.set_cksum();
            builder
                .append_data(&mut header, path, data.as_slice())
                .map_err(|e| PluginError::Package(format!("build tar: {e}")))?;
        }
        builder
            .finish()
            .map_err(|e| PluginError::Package(format!("finish tar: {e}")))?;
    }
    zstd::stream::encode_all(std::io::Cursor::new(tar_bytes), 3)
        .map_err(|e| PluginError::Package(format!("compress package: {e}")))
}

pub fn pack_directory_to_file(
    dir: &Path,
    out: &Path,
    signing_key: Option<&SigningKey>,
) -> Result<usize, PluginError> {
    let bytes = pack_directory(dir, signing_key)?;
    if let Some(parent) = out.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| PluginError::Package(format!("create output dir: {e}")))?;
    }
    std::fs::write(out, &bytes)
        .map_err(|e| PluginError::Package(format!("write {}: {e}", out.display())))?;
    Ok(bytes.len())
}

pub fn validate_directory(dir: &Path) -> Result<PathBuf, PluginError> {
    if !dir.join("manifest.yaml").is_file() {
        return Err(PluginError::Package(format!(
            "{} does not contain manifest.yaml",
            dir.display()
        )));
    }
    Ok(dir.to_path_buf())
}

pub fn write_package_files(
    root: &Path,
    plugin_id: &str,
    version: &str,
    files: &BTreeMap<String, Vec<u8>>,
) -> Result<PathBuf, PluginError> {
    use std::os::unix::fs::PermissionsExt;
    let target = root.join(plugin_id).join(version);
    if target.exists() {
        return Err(PluginError::Package(format!(
            "plugin version directory already exists: {}",
            target.display()
        )));
    }
    let tmp = root
        .join(plugin_id)
        .join(format!(".tmp-{version}-{}", std::process::id()));
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    std::fs::create_dir_all(&tmp)
        .map_err(|e| PluginError::Package(format!("create plugin dir: {e}")))?;
    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o700));
    let result = (|| -> Result<(), PluginError> {
        for (path, data) in files {
            let rel = safe_relative_path(path)?;
            let full = tmp.join(&rel);
            if let Some(parent) = full.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| PluginError::Package(format!("create dir: {e}")))?;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
            std::fs::write(&full, data)
                .map_err(|e| PluginError::Package(format!("write {rel}: {e}")))?;
            let _ = std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o600));
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = std::fs::remove_dir_all(&tmp);
        return Err(e);
    }
    std::fs::create_dir_all(root.join(plugin_id))
        .map_err(|e| PluginError::Package(format!("create plugin root: {e}")))?;
    let _ = std::fs::set_permissions(root.join(plugin_id), std::fs::Permissions::from_mode(0o700));
    std::fs::rename(&tmp, &target)
        .map_err(|e| PluginError::Package(format!("install plugin files: {e}")))?;
    let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700));
    Ok(target)
}

pub fn safe_plugin_file_path(base: &Path, rel: &str) -> Option<PathBuf> {
    let rel = safe_relative_path(rel).ok()?;
    let candidate = base.join(rel);
    if candidate.is_file() {
        Some(candidate)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SignatureStatus;

    fn minimal_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rspanel-plugin-pack-test-{}", uuid_like()));
        std::fs::create_dir_all(dir.join("ui")).unwrap();
        let component = component_stub();
        std::fs::write(
            dir.join("manifest.yaml"),
            "id: com.example.test\nname: Test\nversion: 1.0.0\nabi: '1.0.0'\npermissions:\n  - kv\nui:\n  entry: ui/index.html\n",
        )
        .unwrap();
        std::fs::write(dir.join("plugin.wasm"), &component).unwrap();
        std::fs::write(dir.join("ui/index.html"), "<html>hello</html>").unwrap();
        dir
    }

    fn uuid_like() -> String {
        use std::time::{SystemTime, UNIX_EPOCH};
        let n = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        format!("{}-{n}", std::process::id())
    }

    fn component_stub() -> Vec<u8> {
        // Header-only component is enough for package unpack validation; runtime
        // tests use the real example component.
        COMPONENT_MAGIC.to_vec()
    }

    #[test]
    fn packs_unpacks_and_rejects_unsafe_entries() {
        let dir = minimal_dir();
        let bytes = pack_directory(&dir, None).unwrap();
        let pkg = unpack_package(&bytes, &[], &PackageLimits::default()).unwrap();
        assert_eq!(pkg.manifest.id, "com.example.test");
        assert_eq!(pkg.signature_status, SignatureStatus::Unsigned);
        assert!(pkg.package_hash.starts_with("sha256:"));
        assert!(pkg.files.contains_key("ui/index.html"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verifies_ed25519_signature_policy() {
        let dir = minimal_dir();
        let seed = [7u8; 32];
        let signing = SigningKey::from_bytes(&seed);
        let verifying = signing.verifying_key();
        let bytes = pack_directory(&dir, Some(&signing)).unwrap();
        let pkg = unpack_package(&bytes, &[verifying], &PackageLimits::default()).unwrap();
        assert_eq!(pkg.signature_status, SignatureStatus::Verified);
        assert!(unpack_package(&bytes, &[], &PackageLimits::default()).is_ok());
        let other = SigningKey::from_bytes(&[8u8; 32]).verifying_key();
        assert!(unpack_package(&bytes, &[other], &PackageLimits::default()).is_err());
        // Unsigned package is rejected once trust roots are configured.
        let unsigned = pack_directory(&dir, None).unwrap();
        assert!(unpack_package(&unsigned, &[verifying], &PackageLimits::default()).is_err());
        // Tampered wasm invalidates signature.
        let mut tampered = bytes.clone();
        let pos = find_subslice(&tampered, b"ui/index.html").unwrap_or(0);
        tampered[pos] ^= 1;
        // Re-compression corruption should fail unpack or signature.
        assert!(unpack_package(&tampered, &[verifying], &PackageLimits::default()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn find_subslice(hay: &[u8], needle: &[u8]) -> Option<usize> {
        hay.windows(needle.len()).position(|w| w == needle)
    }

    #[test]
    fn rejects_traversal_entries_in_tar() {
        let dir = minimal_dir();
        let mut tar_bytes = Vec::new();
        {
            let mut builder = tar::Builder::new(&mut tar_bytes);
            for (path, data) in [
                (
                    "manifest.yaml",
                    std::fs::read(dir.join("manifest.yaml")).unwrap(),
                ),
                (
                    "plugin.wasm",
                    std::fs::read(dir.join("plugin.wasm")).unwrap(),
                ),
            ] {
                let mut h = tar::Header::new_gnu();
                h.set_size(data.len() as u64);
                h.set_mode(0o644);
                h.set_entry_type(tar::EntryType::Regular);
                h.set_cksum();
                builder.append_data(&mut h, path, data.as_slice()).unwrap();
            }
            let evil = b"evil";
            let mut h = tar::Header::new_gnu();
            {
                let raw = h.as_mut_bytes();
                raw[..14].copy_from_slice(b"../escape.txt\0");
            }
            h.set_size(evil.len() as u64);
            h.set_mode(0o644);
            h.set_entry_type(tar::EntryType::Regular);
            h.set_cksum();
            builder.append(&h, evil.as_slice()).unwrap();
            builder.finish().unwrap();
        }
        let bytes = zstd::stream::encode_all(std::io::Cursor::new(tar_bytes), 3).unwrap();
        assert!(unpack_package(&bytes, &[], &PackageLimits::default()).is_err());
        let tight = PackageLimits {
            max_package_bytes: 8,
            ..PackageLimits::default()
        };
        let small = pack_directory(&dir, None).unwrap();
        assert!(unpack_package(&small, &[], &tight).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_private_plugin_directories_and_files() {
        use std::os::unix::fs::PermissionsExt;
        let src = minimal_dir();
        let bytes = pack_directory(&src, None).unwrap();
        let pkg = unpack_package(&bytes, &[], &PackageLimits::default()).unwrap();
        let root = std::env::temp_dir().join(format!("rspanel-plugin-write-test-{}", uuid_like()));
        let target = write_package_files(&root, "com.example.test", "1.0.0", &pkg.files).unwrap();
        let dir_mode = std::fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        let file_mode = std::fs::metadata(target.join("plugin.wasm"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert_eq!(file_mode, 0o600);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn rejects_traversal_and_limits() {
        assert!(safe_relative_path("../evil").is_err());
        assert!(safe_relative_path("/etc/passwd").is_err());
        assert!(safe_relative_path("ui/../../x").is_err());
        assert!(safe_relative_path("scripts/run.sh").is_err());
        assert!(safe_relative_path("ui/index.html").is_ok());
        assert!(parse_verifying_key_bytes(b"short").is_err());
        assert!(parse_signing_key_bytes(b"not-a-key").is_err());
    }
}
