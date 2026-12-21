# frozen_string_literal: true

# Formula template: replace the version and all checksum placeholders in the tap before publishing.
class Whychanged < Formula
  desc "Local-first CLI that explains what changed since a successful command"
  homepage "https://github.com/TigerWorksOSS/whychanged"
  version "0.1.0"
  license "MIT"

  on_macos do
    if Hardware::CPU.arm?
      url "https://github.com/TigerWorksOSS/whychanged/releases/download/v#{version}/whychanged-aarch64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256"
    else
      url "https://github.com/TigerWorksOSS/whychanged/releases/download/v#{version}/whychanged-x86_64-apple-darwin.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256"
    end
  end

  on_linux do
    if Hardware::CPU.arm?
      url "https://github.com/TigerWorksOSS/whychanged/releases/download/v#{version}/whychanged-aarch64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256"
    else
      url "https://github.com/TigerWorksOSS/whychanged/releases/download/v#{version}/whychanged-x86_64-unknown-linux-gnu.tar.gz"
      sha256 "REPLACE_WITH_RELEASE_SHA256"
    end
  end

  def install
    bin.install "whychanged"
    doc.install "README.md", "LICENSE"
  end

  test do
    assert_match "Usage:", shell_output("#{bin}/whychanged --help")
    assert_match version.to_s, shell_output("#{bin}/whychanged --version")
  end
end
