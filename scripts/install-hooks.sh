#!/bin/sh
# Install the repo's git hooks by pointing core.hooksPath at .githooks.
set -eu
git config core.hooksPath .githooks
echo "Installed hooks (core.hooksPath=.githooks)"
