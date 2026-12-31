# Publishing the packages

`.github/workflows/publish-packages.yml` publishes an existing GitHub release to PyPI, npm and GitHub's container registry. Start it by hand (Actions, "Publish packages", or `gh workflow run publish-packages.yml -f version=X.Y.Z`), with `pypi`, `npm` and `image` chosen as needed. It builds from the release's archives:

| Part | Needs on the release |
| --- | --- |
| PyPI, npm | the five archives for macOS, Debian and Windows, each with its `.sha256` |
| image | `guion-linux-musl-aarch64.tar.gz` and `guion-linux-musl-x86_64.tar.gz`, each with its `.sha256` |

**Do not publish 0.17.0.** Its binary cannot find its standard library when started through a link, as `uv tool install` does, and it has no musl archives. Use a later release. A version published to PyPI or npm cannot be uploaded again, even after it is removed.

## PyPI

The pending trusted publisher is set up (project `guion`, owner `rmichaelthomas`, repository `guion`, workflow `publish-packages.yml`, no environment). The first run creates the project. Nothing else is needed. Renaming the workflow file or adding an `environment:` to its `pypi` job breaks the match.

Check: `uvx guion@X.Y.Z --version`.

## npm: the first publish, from a logged-in machine

npm's trusted publishing is set on a package that already exists, so the six packages are published once by hand. (The other way: add an npm access token that may publish as the repository secret `NPM_TOKEN` and run the workflow with `npm` checked. It publishes with provenance, which a publish from a laptop cannot.)

From a checkout of the repository at its root, with `npm whoami` printing your account:

```sh
VERSION=X.Y.Z
WORK=$(mktemp -d)
gh release download "v$VERSION" --repo rmichaelthomas/guion --dir "$WORK/archives" \
  --pattern 'guion-macos-*' --pattern 'guion-debian-*' --pattern 'guion-windows-*'
python3 distribution/npm/build_packages.py "$WORK"/archives/guion-*.tar.gz "$WORK"/archives/guion-*.zip --out "$WORK/packages"
mkdir "$WORK/tarballs"
for folder in "$WORK"/packages/*; do npm pack "$folder" --pack-destination "$WORK/tarballs"; done
ls "$WORK/tarballs"      # six .tgz files
```

The package people install is `guion-lang`: npm refuses the name `guion` as too similar to `luxon`. The command it installs is `guion`. Publish in this order, `guion-lang` last, so it never points at a package that is not there. npm asks for a second factor on each.

```sh
npm publish "$WORK/tarballs/guion-darwin-arm64-$VERSION.tgz" --access public
npm publish "$WORK/tarballs/guion-darwin-x64-$VERSION.tgz" --access public
npm publish "$WORK/tarballs/guion-linux-arm64-$VERSION.tgz" --access public
npm publish "$WORK/tarballs/guion-linux-x64-$VERSION.tgz" --access public
npm publish "$WORK/tarballs/guion-win32-x64-$VERSION.tgz" --access public
npm publish "$WORK/tarballs/guion-lang-$VERSION.tgz" --access public
```

Check:

```sh
npm view guion version optionalDependencies
(cd "$(mktemp -d)" && npm install "guion-lang@$VERSION" && npx guion --version)
```

If npm refuses a name, stop: `guion` must not be published depending on a package that is missing.

## npm: switching to trusted publishing

For **each** of the six packages, on npmjs.com open the package, then Settings, then Trusted Publisher, choose GitHub Actions and enter:

- Organization or user: `rmichaelthomas`
- Repository: `guion`
- Workflow filename: `publish-packages.yml`
- Environment name: leave empty
- Allowed actions: tick **`npm publish`** (without it only staged publishing is allowed)

Then delete the `NPM_TOKEN` secret if one was added (the workflow uses a token whenever the secret exists), and revoke the token on npmjs.com. Under each package's Settings, Publishing access, "Require two-factor authentication and disallow tokens" closes the other way in.

## Container image

The first push creates `ghcr.io/rmichaelthomas/guion` as a **private** package. Once, make it public: on GitHub, your profile, Packages, `guion`, Package settings, Danger Zone, Change visibility, Public. This cannot be undone.

If a later push is refused with a permission error, open the same Package settings and, under "Manage Actions access", give the `guion` repository the Write role.

Check, from a machine that is not logged in to ghcr.io:

```sh
docker run --rm ghcr.io/rmichaelthomas/guion:X.Y.Z --version
```

`latest` moves only when the version published is the repository's newest release.

## Reruns

A rerun skips what is already there: PyPI skips existing files, npm skips versions already published, and the image tags are pushed again.

## Not yet tried

The workflow has not been run. The npm and GitHub screens above are described from their documentation.
