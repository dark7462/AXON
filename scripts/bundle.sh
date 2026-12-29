#!/usr/bin/env bash
# Stage the native program separately from its platform-specific Python environment.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/build.sh
dir="$PWD/target/dist/axon-linux-x86_64"
mkdir -p "$dir"
AXON_STAGE_ONLY=1 PREFIX="$dir" ./scripts/install.sh
install -Dm644 python/pyproject.toml "$dir/share/axon/pyproject.toml"
install -Dm644 README.md GUIDE.md PROGRESS.md ROADMAP.md CONTRIBUTING.md AGENTS.md CHANGELOG.md LICENSE -t "$dir"
install -Dm644 docs/architecture.md "$dir/docs/architecture.md"
install -Dm755 scripts/setup-runtime.sh "$dir/setup-runtime.sh"
install -Dm644 packaging/arch/PKGBUILD "$dir/packaging/arch/PKGBUILD"
sed -i 's|(examples/|(share/axon/examples/|g' "$dir/README.md" "$dir/GUIDE.md"
# Explicit paths keep local environments and any extra files out of the archive.
cd target/dist
name=axon-linux-x86_64
tar -czf "$name.tar.gz" "$name"/{README.md,GUIDE.md,PROGRESS.md,ROADMAP.md,CONTRIBUTING.md,AGENTS.md,CHANGELOG.md,LICENSE} \
    "$name"/{docs/architecture.md,packaging/arch/PKGBUILD,bin/axon,lib/axon/harper-ls,setup-runtime.sh} \
    "$name"/share/{applications/axon.desktop,icons/hicolor/scalable/apps/axon.svg,licenses/axon/LICENSE,licenses/axon/OFL.txt,licenses/axon/AUTHORS.txt,licenses/axon/Alacritty-APACHE.txt,licenses/axon/Symbols-MIT.txt,licenses/axon/Harper-APACHE.txt} \
    "$name"/share/axon/pyproject.toml "$name"/share/axon/examples/{batchnorm,bigram,classical_ml,cnn,makemore,mlp,plots,transformer}.ipynb
