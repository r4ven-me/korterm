# Build, check and install KorTerm. Plain cargo underneath; no containers involved.

PREFIX      ?= $(HOME)/.local
BINDIR      := $(PREFIX)/bin
APPDIR      := $(PREFIX)/share/applications
METAINFO_DIR := $(PREFIX)/share/metainfo
MANDIR      := $(PREFIX)/share/man/man1
ICONROOT     := $(PREFIX)/share/icons/hicolor
SMALL_ICON_SIZES := 16 22 24 32 48 64
TRAY_ICON_SIZES := 16 22 24 32 48 64

APP_ID      := me.r4ven.KorTerm
FONTDIR     := $(PREFIX)/share/fonts/korterm

CARGO       ?= cargo
BIN         := target/release/korterm

VER            ?=
PKGS_DIR       ?= $(abspath $(CURDIR)/../../pkgs)
PKGS_REPO      ?= apps/korterm
ORIGIN_REMOTE  ?= origin
PUBLIC_REMOTE  ?= public
RELEASE_BRANCH ?= main
export VER PKGS_DIR PKGS_REPO ORIGIN_REMOTE PUBLIC_REMOTE RELEASE_BRANCH

# An empty PREFIX would install into /bin and /share.
ifeq ($(strip $(PREFIX)),)
$(error PREFIX must not be empty)
endif

.PHONY: help build run test lint check packages sign publish-public publish-public-pkgs publish-origin publish-origin-pkgs publish-pkgs release install uninstall clean clean-debug

.DEFAULT_GOAL := help

help: ## Show this help
	@grep -E '^[a-z-]+:.*## ' $(MAKEFILE_LIST) | awk -F':.*## ' '{printf "  %-20s %s\n", $$1, $$2}'

build: ## Build the release binary
	$(CARGO) build --release --locked

run: ## Run the debug build
	$(CARGO) run

test: ## Run all tests
	$(CARGO) test --workspace --locked

lint: ## Check formatting and run clippy with warnings as errors
	$(CARGO) fmt --check
	$(CARGO) clippy --workspace --all-targets --locked -- -D warnings

check: lint test ## Lint and test

packages: ## Build the .deb, .rpm and Arch packages in dist/ (needs Docker)
	scripts/build-packages.sh

sign: ## Collect dist packages for VER (or Cargo.toml version) and sign with GPG
	scripts/release.sh sign

publish-public: ## Push code branch and release tag to GitHub (public remote)
	scripts/release.sh publish-public

publish-public-pkgs: ## Publish signed packages, SHA256SUMS and GPG key to GitHub Releases
	scripts/release.sh publish-public-pkgs

publish-origin: ## Push code branch and release tag to Forgejo (origin remote)
	scripts/release.sh publish-origin

publish-origin-pkgs: ## Publish signed packages, signatures, SHA256SUMS and key to Forgejo Releases
	scripts/release.sh publish-origin-pkgs

publish-pkgs: ## Publish signed packages to pkgs.r4ven.me repositories
	scripts/release.sh publish-pkgs

release: ## Full release: check, build packages, sign, publish code and packages [VER=vX.Y.Z]
	scripts/release.sh prepare
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) check
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) packages
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) sign
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) publish-public
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) publish-public-pkgs
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) publish-origin
	env -u FORGEJO_TOKEN -u FORGEJO_PUBLIC_TOKEN $(MAKE) publish-pkgs
	$(MAKE) publish-origin-pkgs

install: build ## Install the binary, desktop entry, icons and fonts under PREFIX (default ~/.local)
	install -Dm755 "$(BIN)" "$(BINDIR)/korterm"
	install -d "$(APPDIR)"
	# perl takes the path from the environment, so '&' or '|' in BINDIR cannot alter the replacement.
	BINDIR="$(BINDIR)" perl -pe 's/\@BINDIR\@/$$ENV{BINDIR}/g' "data/$(APP_ID).desktop" > "$(APPDIR)/$(APP_ID).desktop"
	chmod 644 "$(APPDIR)/$(APP_ID).desktop"
	install -Dm644 "data/$(APP_ID).metainfo.xml" "$(METAINFO_DIR)/$(APP_ID).metainfo.xml"
	install -Dm644 "data/korterm.1" "$(MANDIR)/korterm.1"
	for s in $(SMALL_ICON_SIZES); do install -Dm644 "data/icons/$${s}x$${s}.png" "$(ICONROOT)/$${s}x$${s}/apps/$(APP_ID).png"; done
	for s in $(TRAY_ICON_SIZES); do install -Dm644 "data/icons/tray-$${s}x$${s}.png" "$(ICONROOT)/$${s}x$${s}/apps/$(APP_ID)-tray.png"; done


	install -Dm644 "data/$(APP_ID).png" "$(ICONROOT)/512x512/apps/$(APP_ID).png"
	install -d "$(FONTDIR)"
	install -m644 packaging/fonts/HackNerdFontMono-*.ttf "$(FONTDIR)/"
	-fc-cache -f "$(FONTDIR)" 2>/dev/null
	-update-desktop-database "$(APPDIR)" 2>/dev/null
	if [ -f "$(PREFIX)/share/icons/hicolor/index.theme" ]; then gtk-update-icon-cache -q "$(PREFIX)/share/icons/hicolor"; fi

uninstall: ## Remove what install put in PREFIX
	rm -f "$(BINDIR)/korterm" "$(APPDIR)/$(APP_ID).desktop" "$(METAINFO_DIR)/$(APP_ID).metainfo.xml" "$(MANDIR)/korterm.1" "$(ICONROOT)/512x512/apps/$(APP_ID).png"
	for s in $(SMALL_ICON_SIZES); do rm -f "$(ICONROOT)/$${s}x$${s}/apps/$(APP_ID).png"; done
	for s in $(TRAY_ICON_SIZES); do rm -f "$(ICONROOT)/$${s}x$${s}/apps/$(APP_ID)-tray.png"; done

	rm -rf "$(FONTDIR)"
	rm -f "$(ICONROOT)/scalable/actions/$(APP_ID)-split-stack-symbolic.svg"
	-update-desktop-database "$(APPDIR)" 2>/dev/null

clean-debug: ## Remove debug/test build artifacts, keeping release builds
	$(CARGO) clean --profile dev

clean: ## Remove build artifacts
	$(CARGO) clean
