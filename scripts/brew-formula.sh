#!/usr/bin/env bash
# Write the Homebrew formula for a release to stdout, from its SHA256SUMS.
#
#   scripts/brew-formula.sh v0.51.0 dist/SHA256SUMS > anacraft.rb
#
# The formula installs the prebuilt release binaries rather than building
# from source: the OAuth client and the subscription lookup are compiled in
# from repository secrets (see release.yml), so a source build would sign
# nobody in. The release workflow runs this and pushes the result to
# mehfuzh/homebrew-tap.
set -euo pipefail

tag="$1"
sums="$2"
version="${tag#v}"
base="https://github.com/mehfuzh/anacraft/releases/download/${tag}"

sha() {
  local asset="anacraft-${tag}-$1.tar.gz"
  local found
  found=$(awk -v a="$asset" '$2 == a || $2 == "*"a { print $1 }' "$sums")
  if [ -z "$found" ]; then
    echo "no checksum for $asset in $sums" >&2
    exit 1
  fi
  echo "$found"
}

cat <<RUBY
class Anacraft < Formula
  desc "Google Analytics for marketers: Claude audits your site and watches what moves"
  homepage "https://anacraft.dev"
  version "${version}"
  license "BUSL-1.1"

  on_macos do
    on_arm do
      url "${base}/anacraft-${tag}-aarch64-apple-darwin.tar.gz"
      sha256 "$(sha aarch64-apple-darwin)"
    end
    on_intel do
      url "${base}/anacraft-${tag}-x86_64-apple-darwin.tar.gz"
      sha256 "$(sha x86_64-apple-darwin)"
    end
  end

  on_linux do
    on_arm do
      url "${base}/anacraft-${tag}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "$(sha aarch64-unknown-linux-musl)"
    end
    on_intel do
      url "${base}/anacraft-${tag}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "$(sha x86_64-unknown-linux-musl)"
    end
  end

  def install
    bin.install "craft"
    bin.install_symlink "craft" => "anacraft"
  end

  def caveats
    <<~EOS
      Run \`craft\` to sign in with Google, pick or set up your site, and see
      Claude's audit of what is missing and what to do, beside what moved.
      \`craft dash\` is the live dashboard; \`craft --help\` lists the rest.
    EOS
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/craft --version")
  end
end
RUBY
