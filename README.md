# TalkFast

Fast, lean Linux desktop client for the chat of Nextcloud Talk. Built natively with Rust and GTK4/libadwaita, without a browser engine.

**Status:** test version (milestone M2). Sign-in, chat, notifications, search and tray are usable; an accessibility review with a screen reader is still pending.

- User guide: [`docs/user-guide.md`](docs/user-guide.md) (German: [`docs/user-guide.de.md`](docs/user-guide.de.md))
- Plan: [`PLAN.md`](PLAN.md)
- Chat view prototype with measurements: [`spikes/gtk-chat`](spikes/gtk-chat/README.md)

## Development

```sh
cargo test --workspace                          # unit and mock tests
scripts/dev-server.sh up                        # local Nextcloud 35 + Talk in Docker (port 18080)
set -a; . target/dev-server.env; set +a
cargo test -p talk-api --test live -- --ignored --test-threads=1 # tests against the local server
cargo test -p talk-auth --test live -- --ignored --test-threads=1 # login, logout, keyring
cargo test -p talk-core --test live -- --ignored # two cores: chat, read marker, notification, restart, logout
scripts/dev-server.sh down                      # remove container and test data
```

`scripts/dev-server.sh` creates the test users `alice` and `bob` with random passwords. The credentials are in `target/dev-server.env`, which is not checked in.

The keyring test writes a test entry (application `talkfast-test`) into the session keyring and deletes it afterwards.

### Run the app

```sh
cargo run -p talkfast                           # language follows the system (English or German)
LANGUAGE=de cargo run -p talkfast               # force German
```

Requirements: GTK ≥ 4.14, libadwaita ≥ 1.5, gettext (`msgfmt`) to build, a Secret Service keyring (e.g. GNOME Keyring or KWallet). The app keeps its cache in `$XDG_DATA_HOME/talkfast`. The app ID is `com.nbarby.TalkFast`.

### Log

The app writes warnings and failed requests (method, path without room token, HTTP status; no query, headers or contents) to stderr. Started from the application menu or over D-Bus, they end up in the journal:

```sh
journalctl --user -t talkfast -e
TALKFAST_LOG=debug target/release/talkfast   # also successful requests
```

### Measure performance

```sh
set -a; . target/dev-server.env; set +a
scripts/seed-dev-load.py                        # 200 rooms and "Lasttest" with 5000 messages (takes ~20 min)
cargo build --release -p talkfast               # then sign in once in the app
kwin_wayland --virtual --no-lockscreen --socket talkfast-measure &
export WAYLAND_DISPLAY=talkfast-measure
scripts/measure-app.sh startup                  # start until the room list from the cache
scripts/measure-app.sh scroll <token>           # frame times while scrolling up
scripts/measure-app.sh idle <token>             # PSS and CPU after 5 min with an open room
```

Measurements run in a separate, virtual KWin: a window hidden behind the terminal gets no frame callbacks from the compositor and does not draw. Set `XDG_DATA_HOME` to a test directory to keep the measurement cache separate.

### Translations

Source texts are English; translations are in `crates/talkfast/po/`. Messages from the core crates (errors shown in the app) are marked with `tr("…")` and translated in the UI; their files are listed in `po/POTFILES` too. After text changes, update the template and catalogs:

```sh
cd crates/talkfast
xgettext --from-code=UTF-8 --language=Rust --keyword=gettext --keyword=ngettext:1,2 \
  --keyword=gettext_f --keyword=ngettext_f:1,2 --keyword=tr --add-comments=Translators \
  --package-name=talkfast --files-from=po/POTFILES -o po/talkfast.pot
msgmerge --update --backup=none po/de.po po/talkfast.pot
```

New languages go into `po/LINGUAS`.

### Build the test package

```sh
scripts/package.sh
```

Builds `target/dist/talkfast-<version>-x86_64.tar.gz` with a checksum in an Ubuntu 24.04 container (Docker). It runs on Ubuntu 24.04 and newer distributions (GTK 4.14, libadwaita 1.5). The archive contains `install.sh`, which installs into `~/.local`, and `uninstall.sh`. `PACKAGE_LABEL=<name>` replaces the version in the file name.

### Publish a release

The Rust version for releases is set in `rust-toolchain.toml` and is raised on purpose.

Create and publish a release on GitHub, e.g. with the tag `v0.1.0-test2`. The workflow `.github/workflows/release.yml` then checks (fmt, clippy, tests), builds on Ubuntu 24.04 and attaches `talkfast-<tag>-x86_64.tar.gz` with a checksum to the release. If a step fails, the release stays without files.

## License

GPL-3.0-or-later, see [`LICENSE`](LICENSE).
