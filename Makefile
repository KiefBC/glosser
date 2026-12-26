CARGO_TARGET_DIR ?= target
RELEASE := $(CARGO_TARGET_DIR)/release
APP := $(RELEASE)/Twitch Glosser.app
ICONSET := $(RELEASE)/AppIcon.iconset
ICON := $(RELEASE)/AppIcon.icns
VERSION := $(shell awk -F '"' '/^version = / { print $$2; exit }' Cargo.toml)

.PHONY: macos-app

macos-app:
	test "$$(uname -s)" = Darwin
	cargo build --release --features gpui-ui --bin twitch-glosser --target-dir "$(CARGO_TARGET_DIR)"
	mkdir -p "$(APP)/Contents/MacOS" "$(APP)/Contents/Resources" "$(ICONSET)"
	install -m 755 "$(RELEASE)/twitch-glosser" "$(APP)/Contents/MacOS/twitch-glosser"
	sed 's/@VERSION@/$(VERSION)/g' packaging/macos/Info.plist > "$(APP)/Contents/Info.plist"
	plutil -lint "$(APP)/Contents/Info.plist"
	@set -e; if [ ! -s "$(ICON)" ] || ! cmp -s packaging/macos/AppIcon.svg "$(RELEASE)/AppIcon.svg"; then \
		for size in 16 32 128 256 512; do \
			sips -s format png -Z "$$size" packaging/macos/AppIcon.svg --out "$(ICONSET)/icon_$${size}x$${size}.png" >/dev/null; \
			sips -s format png -Z "$$((size * 2))" packaging/macos/AppIcon.svg --out "$(ICONSET)/icon_$${size}x$${size}@2x.png" >/dev/null; \
		done; \
		iconutil -c icns "$(ICONSET)" -o "$(ICON)"; \
		cp packaging/macos/AppIcon.svg "$(RELEASE)/AppIcon.svg"; \
	fi
	cp "$(ICON)" "$(APP)/Contents/Resources/AppIcon.icns"
	codesign --force --sign - "$(APP)"
	codesign --verify --strict --verbose "$(APP)"
	ditto -c -k --norsrc --keepParent "$(APP)" "$(RELEASE)/Twitch Glosser.zip"

.PHONY: test-core test-gui verify

test-core:
	cargo test $(CARGO_FLAGS) --lib $(FILTER)

test-gui:
	cargo test $(CARGO_FLAGS) --features gpui-ui --bin twitch-glosser $(FILTER)

# Keep the two Cargo invocations sequential, even under make -j.
verify:
	cargo test $(CARGO_FLAGS) --features gpui-ui
	cargo clippy $(CARGO_FLAGS) --features gpui-ui --all-targets --no-deps -- -D warnings
