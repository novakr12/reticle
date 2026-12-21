# Distribution Packaging

Packaging definitions for **Reticle** (`reticle`):

- **Debian / Ubuntu (`.deb`)**: [`packaging/deb/build-deb.sh`](deb/build-deb.sh)
- **Linux Binary Tarball (`.tar.gz`)**: [`packaging/linux/build-tarball.sh`](linux/build-tarball.sh)
- **Fedora COPR (`.spec` + SRPM)**: [`packaging/rpm/`](rpm/) and [`.copr/Makefile`](../.copr/Makefile)
- **Arch AUR (`PKGBUILD` + `.SRCINFO`)**: [`packaging/aur/`](aur/)
- **Windows Installer (Inno Setup 6)**: [`packaging/windows/reticle.iss`](windows/reticle.iss)

---

## 1. Debian / Ubuntu (`.deb`) & Linux Tarball

Release workflows automatically attach `reticle_<version>_amd64.deb` and `reticle-<version>-x86_64-linux.tar.gz` to GitHub Releases.

Build locally after `cargo build --release --locked`:

```bash
bash packaging/deb/build-deb.sh 0.1.0 target/release dist/linux
bash packaging/linux/build-tarball.sh 0.1.0 target/release dist/linux
```

## 2. Fedora COPR

COPR builds directly from this repository using [`.copr/Makefile`](../.copr/Makefile) (`make_srpm`), which vendors Cargo dependencies into a temporary `cargo-vendor/` archive.

### One-time COPR setup

1. Create a project on <https://copr.fedorainfracloud.org> (for example `novakr12/reticle`) targeting your Fedora releases.
2. Add package **`reticle`** with **Source Type: SCM**:
   - Clone URL: `https://github.com/novakr12/reticle`
   - Spec File: `packaging/rpm/reticle.spec`
   - SRPM Build Method: **make_srpm**
3. To auto-trigger COPR rebuilds from GitHub Actions on release tags:
   - Add GitHub repo secret `COPR_CONFIG` with the contents of `~/.config/copr`.
   - Add GitHub repo variable `COPR_PROJECT` = `<username>/reticle`.

Users install with:

```bash
sudo dnf copr enable novakr12/reticle
sudo dnf install reticle
```

### Local SRPM smoke test

```bash
mkdir -p /tmp/reticle-srpms
bash packaging/rpm/build-srpm.sh packaging/rpm/reticle.spec /tmp/reticle-srpms
```

## 3. Arch Linux (AUR)

### One-time AUR setup

1. Add an SSH key on <https://aur.archlinux.org>.
2. Push the initial package files:

   ```bash
   git clone ssh://aur@aur.archlinux.org/reticle.git /tmp/aur-reticle
   cp packaging/aur/reticle/PKGBUILD packaging/aur/reticle/.SRCINFO /tmp/aur-reticle/
   (cd /tmp/aur-reticle && git add PKGBUILD .SRCINFO && git commit -m "Initial import: reticle 0.1.0" && git push)
   ```

3. To auto-push updates on GitHub Releases:
   - Add GitHub repo secret `AUR_SSH_PRIVATE_KEY`.
   - Add GitHub repo variable `AUR_PUBLISH` = `true`.

Update locally without pushing:

```bash
bash packaging/aur/update-aur.sh 0.1.0
```

## 4. Windows

On Windows release tags, GitHub Actions builds `reticle.exe`, packages `reticle-<version>-x86_64-portable.zip`, and compiles `packaging/windows/reticle.iss` with Inno Setup 6 into `reticle-<version>-x86_64-setup.exe`.
