# Installs for the current user by default. For everyone:
#   make build && sudo make install PREFIX=/usr/local
PREFIX ?= $(HOME)/.local
SHARE   = $(DESTDIR)$(PREFIX)/share
ICON    = $(SHARE)/icons/hicolor/scalable/apps/mediarust.svg
SAMPLES ?= target/samples
FILE   ?=

.DEFAULT_GOAL := help
.PHONY: help run build test lint fmt check samples compare icon install uninstall refresh clean

help: ## Show this list
	@awk -F ':.*## ' '/^[a-z]+:.*## / {printf "  make %-10s %s\n", $$1, $$2}' $(MAKEFILE_LIST)

run: ## Build and start the window (make run FILE=film.mkv)
	cargo run --release -p mediarust-gui -- $(if $(FILE),"$(FILE)")

build: ## Build both programs, optimised
	cargo build --release --locked

test: ## Run all tests
	cargo test --workspace --locked

lint: ## Check formatting and common mistakes
	cargo fmt --all --check
	cargo clippy --workspace --all-targets --locked -- -D warnings

fmt: ## Format the code
	cargo fmt --all

check: lint test ## What CI runs: do this before a push

samples: ## Make media files for "make compare" (needs ffmpeg)
	sh tests/make-samples.sh "$(SAMPLES)"

compare: ## Show differences to MediaInfo (needs mediainfo and samples)
	cargo build --locked -p mediarust
	python3 -I tools/compare.py "$(SAMPLES)"/*

icon: ## Make the window icon from the SVG (needs rsvg-convert)
	rsvg-convert -w 128 -h 128 gui/data/mediarust.svg -o gui/data/mediarust.png

# Doesn't build by itself, so that "sudo make install" never runs cargo as root.
install: ## Install the programs, menu entry, "Open with" and right-click entry
	@test -x target/release/mediarust-gui -a -x target/release/mediarust || { echo "Run 'make build' first."; exit 1; }
	install -Dm755 target/release/mediarust "$(DESTDIR)$(PREFIX)/bin/mediarust"
	install -Dm755 target/release/mediarust-gui "$(DESTDIR)$(PREFIX)/bin/mediarust-gui"
	install -Dm644 gui/data/mediarust.svg "$(ICON)"
	install -Dm644 -t "$(SHARE)/licenses/mediarust" LICENSE LICENSE-MediaInfo
	sh tools/install-menus.sh "$(PREFIX)" "$(DESTDIR)"
	@$(MAKE) --no-print-directory refresh

uninstall: ## Remove what install added
	rm -f "$(DESTDIR)$(PREFIX)/bin/mediarust" "$(DESTDIR)$(PREFIX)/bin/mediarust-gui" "$(ICON)" \
	  "$(SHARE)/applications/mediarust.desktop" "$(SHARE)/nemo/actions/mediarust.nemo_action" \
	  "$(SHARE)/kio/servicemenus/mediarust.desktop"
	rm -rf "$(SHARE)/licenses/mediarust"
	@$(MAKE) --no-print-directory refresh

# Tells the desktop about the change. Skipped for staged installs. An icon cache
# is only updated if there is one: a new one would hide icons added later.
refresh:
	@if [ -z "$(DESTDIR)" ]; then \
	  update-desktop-database -q "$(SHARE)/applications" 2>/dev/null; \
	  if [ -f "$(SHARE)/icons/hicolor/icon-theme.cache" ]; then gtk-update-icon-cache -qtf "$(SHARE)/icons/hicolor"; fi; \
	  touch "$(SHARE)/icons/hicolor" 2>/dev/null; \
	fi; true

clean: ## Delete build files (target/)
	cargo clean
