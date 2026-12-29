# Governance

RsPanel is a small, maintainer-led open-source project. This document makes decision-making, review, branch and release responsibilities explicit so contributors know how to participate.

## Maintainer

| Name | GitHub | Responsibilities |
|------|--------|------------------|
| DingVero | [@DingWH03](https://github.com/DingWH03) | Project direction, docs/architecture decisions, code review/merge, security response, releases, repository/CI administration |

Maintainer contact: [dingvero@outlook.com](mailto:dingvero@outlook.com) (also used for private security reports as a fallback to GitHub Security Advisories).

`@DingWH03` is the code owner in `.github/CODEOWNERS`. The maintainer is the final decision maker for scope, architecture, releases and security handling.

## Decision making

- **Documentation-driven**: for RsPanel, requirements, architecture, protocols, data model, security defaults and module boundaries are documented before or together with implementation. Significant changes require an ADR (`docs/adr/`) or an update to existing design docs agreed in an issue/PR.
- **Consensus first**: discuss in issues/PRs and incorporate review feedback. Small documentation/code fixes can be merged after CI passes and maintainer review.
- **Roadmap and priorities**: delivered capabilities live in `docs/features.md`; planned features, maintainability and security work are tracked in `docs/roadmap.md` (unique active plan entry, `ISSUE-NNN`). Opening an issue or PR does not guarantee acceptance.
- **Security**: handled privately with priority per [SECURITY.md](SECURITY.md); the maintainer coordinates disclosure timing.
- **CI/release authority**: only maintainers can push protected branches, add repository secrets, approve releases, or publish tags/artifacts upstream.

## Branches, review and merge

- **Branch model**: `develop` (integration) → `RC` (release candidate) → `master` (releasable). Feature/fix/docs PRs target `develop`; promotions use PRs `develop → RC` and `RC → master`; releases are tagged from `master`.
- **Merge policy (mandatory)**: every PR — including feature/fix/docs PRs and promotion PRs — is merged with a **merge commit**; squash merges and rebase merges are disabled and must not be used. `master` does not require linear history so merge commits keep the shared ancestry across `develop → RC → master` and prevent repeated promotion conflicts.
- Branch and tag rulesets protect `develop`, `RC`, `master` and release tags (no deletion/force-push; PR + review requirements on `RC`/`master` with merge-commit-only merge methods); admins can bypass only for documented emergencies.
- At least one maintainer review is expected; the maintainer may self-merge their own changes after CI passes. All code contributions require DCO sign-off (`Signed-off-by`), no CLA.
- CI checks (`.github/workflows/`) should be green before merge. Exceptions (e.g. unavailable external runner) must be documented in the PR with explicit verification notes.
- Generated files (OpenAPI exported spec, generated frontend types, etc.) must be regenerated, never hand-edited.

## Releases

- Version source of truth: root `VERSION`; tags use `vX.Y.Z` on `master`; release workflow checks tag/VERSION/CHANGELOG consistency.
- Artifacts and signing status are documented in [docs/release-process.md](docs/release-process.md).
- Release artifacts are produced by GitHub Actions from tagged commits; manual uploads from forks or unverified commits are not official releases.

## Becoming a maintainer

There is no fixed contributor ladder yet. Maintainer access may be offered to contributors who consistently show good judgment, help with review/testing/documentation, respect the Code of Conduct, and handle security/community issues constructively. The current maintainer makes the final decision and documents role changes here.

## Code of Conduct

All spaces are governed by [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Reports go to the maintainer contact above and are handled promptly and confidentially.
