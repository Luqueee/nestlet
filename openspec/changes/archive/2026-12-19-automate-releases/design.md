# Design

## Decisions

- **Preparation stays local and opens no pull request.** `release:prepare host` rebuilds the guest assets with Docker, which CI also does, but a pull request opened by `GITHUB_TOKEN` does not trigger the `pull_request` checks, and a stored personal token is a standing credential. The script leaves the change in the working tree; the owner reviews, commits and opens the pull request, and CI rebuilds and compares the pin as before.
- **All edits computed first.** Every Cargo.toml and the manifest are edited in memory and refused as a whole if any crate is not at the current version; only then are files written. Only `version = "=<current>"` pins change, so a registry dependency that shares the number is untouched.
- **Workflow dispatch, not a tag push, for the SDKs.** A pushed tag would let anyone who can push tags publish to npm; dispatch from `main` is an explicit act and the workflow refuses other refs. The input version must equal the package's, so the published bytes come from a reviewed commit.
- **One version for both SDKs.** They have shipped aligned (0.4.0); the workflow tags `sdks/go/v<version>` with the npm version, after npm accepted the package, so a failed publish tags nothing. The tags are created through the API with the job's token (`contents: write`, only this job), which triggers no other workflow.
- **Trusted publishing.** `id-token: write` lets npm exchange the job's OIDC token for a one-use publish credential; no `NPM_TOKEN` exists. npm 11.21.3 is installed (trusted publishing needs 11.5.1 or later). No dependency cache in the publishing job.
- **Gates repeated.** The workflow runs `npm run verify` and `make -C sdks/go verify` itself instead of trusting an earlier run of the commit.

## Risks

- Whoever can run workflows on `main` can publish; the security key no longer guards npm. A GitHub environment with required reviewers would add a human approval; none exists yet.
- npm publishes, then tagging fails: the package exists without tags. The workflow checks the tags are free before publishing; a failure after that is fixed by creating the tags by hand at the workflow's commit.
- Until the owner configures the trusted publisher on npmjs.com, a non-dry run fails at `npm publish`.
