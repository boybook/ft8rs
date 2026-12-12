# Publishing @boybook/ft8rs-node

The fork publishes **only** `@boybook/ft8rs-node`. Its npm version is
independent of the Rust workspace and desktop app. Use `node-vX.Y.Z` tags,
never desktop `vX.Y.Z` tags. Only stable npm versions are accepted.

## Test without publishing

Run **Node binding and npm** from GitHub Actions on `main`. A manual run
never publishes, even on a tag. Relevant pull requests and pushes to `main`
also build and test. The [workflow](../../.github/workflows/node-publish.yml)
runs the Node 22 decoding suite on five native runners. Linux uses Ubuntu
22.04 (glibc); npm builds override the desktop x86-64-v3 compiler flags.

The pack job combines the tested binaries, checks the package identity,
includes LICENSE and NOTICE, then installs the archive offline and runs a
Node 24 smoke decode. Download the `npm-package` artifact for the `.tgz`
and SHA256SUMS. A local single-platform build is not a release: `npm pack`
deliberately fails if any prebuild is missing.

## One-time setup

1. In GitHub repository settings, protect the `release` environment. Restrict
   deployments to `node-v*` tags and require a reviewer where available. Limit
   who can create matching tags with a repository ruleset.
2. If the scoped package does not yet exist, bootstrap from a reviewed `main`
   run. Download and extract `npm-package` from that exact commit. In an empty
   directory, verify `shasum -a 256 -c SHA256SUMS` and inspect the archive with
   `tar -tzf boybook-ft8rs-node-0.1.0.tgz`. Sign in locally to npm as a
   maintainer of `@boybook` with 2FA. The following **publishes the first
   public version**; run it only after approval:

   ```sh
   npm publish ./boybook-ft8rs-node-0.1.0.tgz --access public --ignore-scripts --registry=https://registry.npmjs.org/
   ```

   Record the bootstrap run's commit in the release notes. Do not push a
   `node-v0.1.0` tag for a version already on npm.
3. In npm package settings, add a [GitHub Actions trusted publisher](https://docs.npmjs.com/trusted-publishers/)
   when the next release is ready. Use these exact values:

   | Field | Value |
   | --- | --- |
   | Organization or user | `boybook` |
   | Repository | `ft8rs` |
   | Workflow filename | `node-publish.yml` |
   | Environment | `release` |
   | Allowed action | direct `npm publish` |

   Complete the first successful OIDC publish within two days of configuration.
   Recreate the configuration if it expires. No `NPM_TOKEN` secret is needed.

## Subsequent releases

Update only `crates/ft8rs-node/package.json` for the npm version. For example,
after bootstrapping 0.1.0, from the repository root:

```sh
npm --prefix crates/ft8rs-node version patch --no-git-tag-version --package-lock=false
git add crates/ft8rs-node/package.json
git commit -m 'Release @boybook/ft8rs-node 0.1.1'
git push origin main
```

Wait for CI on that commit, then **publish** by pushing its matching tag:

```sh
git tag -a node-v0.1.1 -m '@boybook/ft8rs-node 0.1.1'
git push origin node-v0.1.1
```

Only the tag push in `boybook/ft8rs` can enter the OIDC job. Approve the
`release` environment if prompted. The job publishes the verified tarball
with provenance, without rebuilding or executing package scripts. Check
`npm view @boybook/ft8rs-node@0.1.1 dist.integrity dist.attestations`.
