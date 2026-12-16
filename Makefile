# SPDX-License-Identifier: LGPL-2.1-or-later
# SPDX-FileCopyrightText: Copyright (C) 2026 Collabora Ltd.
# Author: Denys Fedoryshchenko <denys.f@collabora.com>

PREFIX ?= $(HOME)/.local
DESTDIR ?=
CARGO ?= cargo

.PHONY: all build test check demo install uninstall deb source test-ui
all: build

build:
	$(CARGO) build --release --locked

demo:
	$(CARGO) run --locked -- --demo

test:
	$(CARGO) test --locked

check: test
	$(CARGO) fmt --check
	$(CARGO) clippy --all-targets --locked -- -D warnings
	desktop-file-validate data/org.zubbix.Zubbix.desktop

install: build
	python3 scripts/package.py install --prefix "$(PREFIX)" --destdir "$(DESTDIR)"

uninstall:
	python3 scripts/package.py uninstall --prefix "$(PREFIX)" --destdir "$(DESTDIR)"

deb: build
	python3 scripts/package.py deb

source:
	python3 scripts/package.py source

test-ui:
	dbus-run-session -- xvfb-run -a env GDK_BACKEND=x11 GTK_A11Y=none GSK_RENDERER=cairo G_DEBUG=fatal-warnings $(CARGO) test --locked desktop_flow -- --ignored --test-threads=1
