## Summary

Describe the change and why it is needed. Link related issues (for example `Closes #123`) and related docs/ADR.

## Type of change

- [ ] Documentation / ADR / roadmap
- [ ] Bug fix
- [ ] Feature / enhancement
- [ ] Refactor / performance
- [ ] Security hardening (describe impact; do not include exploit secrets)
- [ ] CI / packaging / release

## Docs-driven checklist

- [ ] Design/contract docs updated where behavior changed (`docs/architecture.md`, `docs/detailed-design.md`, `docs/protocols.md`, `docs/data-model.md`, `docs/security-model.md`, relevant `docs/modules/*.md`).
- [ ] New or changed architecture/security decisions recorded in an ADR (`docs/adr/`) and indexed.
- [ ] `docs/roadmap.md` updated (new `ISSUE-NNN` registered; completed items moved to `docs/features.md` only after acceptance).
- [ ] `CHANGELOG.md` and bilingual user guides (`docs/user-guide/` and `docs/user-guide/zh-CN/`) updated for user-visible changes; new UI text has zh-CN/en resources.
- [ ] Protocol/data-model/permission/error-code changes update `docs/api/openapi.json` and generated frontend types (never hand-edited).

## Testing

List commands/tests run and platforms verified. If a platform could not be tested locally, say so explicitly.

- [ ] Docs/scripts checks (`python3 scripts/check-docs-links.py`, `./scripts/check-version.sh`)
- [ ] Rust checks (`cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, `cargo test --workspace`, `cargo doc --workspace --no-deps`)
- [ ] Web checks (`pnpm lint`, `pnpm typecheck`, `pnpm test`, `pnpm build`)
- [ ] Not applicable (explain why)

## Checklist

- [ ] I read `CONTRIBUTING.md`, `docs/iteration-workflow.md` and `.opencode/skills/rspanel-workflow/SKILL.md`.
- [ ] Every commit is signed off per DCO (`git commit -s`).
- [ ] I did not commit real secrets, tokens, private keys, database URLs or personal absolute paths.
- [ ] I did not hand-edit generated files.
- [ ] Tests avoid real network/hosts/`~/.ssh` and clean up temporary files.
- [ ] I included screenshots for visible UI changes (if applicable).
