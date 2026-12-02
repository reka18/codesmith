# Homebrew formula for Telchar, installing the prebuilt release binaries.
#
# This is a template: scripts/update-homebrew.sh fills in the version and the
# sha256 of each tarball from a release's SHA256SUMS. Copy the result to
# Formula/telchar.rb in a tap repository (see RELEASING.md).
class Telchar < Formula
  desc "Terminal coding agent, fully local and careful with your machine"
  homepage "https://github.com/reka18/telchar-code"
  version "@VERSION@"
  license "MIT"

  on_macos do
    on_arm do
      url "https://github.com/reka18/telchar-code/releases/download/v#{version}/telchar-#{version}-aarch64-apple-darwin.tar.gz"
      sha256 "@SHA256_AARCH64_APPLE_DARWIN@"
    end
    on_intel do
      url "https://github.com/reka18/telchar-code/releases/download/v#{version}/telchar-#{version}-x86_64-apple-darwin.tar.gz"
      sha256 "@SHA256_X86_64_APPLE_DARWIN@"
    end
  end

  on_linux do
    on_arm do
      url "https://github.com/reka18/telchar-code/releases/download/v#{version}/telchar-#{version}-aarch64-unknown-linux-musl.tar.gz"
      sha256 "@SHA256_AARCH64_UNKNOWN_LINUX_MUSL@"
    end
    on_intel do
      url "https://github.com/reka18/telchar-code/releases/download/v#{version}/telchar-#{version}-x86_64-unknown-linux-musl.tar.gz"
      sha256 "@SHA256_X86_64_UNKNOWN_LINUX_MUSL@"
    end
  end

  def install
    bin.install "telchar"
  end

  # The banner every installer shows (packaging/banner.txt, without the
  # Enter prompt: Homebrew shows caveats after it has finished).
  def caveats
    <<~EOS
      ╔════════════════════════════════════════════════════════════╗
      ║                                                            ║
      ║   ⚒︎  Telchar Code forged successfully                      ║
      ║                                                            ║
      ║  ████████╗███████╗██╗      ██████╗██╗  ██╗ █████╗ ██████╗  ║
      ║  ╚══██╔══╝██╔════╝██║     ██╔════╝██║  ██║██╔══██╗██╔══██╗ ║
      ║     ██║   █████╗  ██║     ██║     ███████║███████║██████╔╝ ║
      ║     ██║   ██╔══╝  ██║     ██║     ██╔══██║██╔══██║██╔══██╗ ║
      ║     ██║   ███████╗███████╗╚██████╗██║  ██║██║  ██║██║  ██║ ║
      ║     ╚═╝   ╚══════╝╚══════╝ ╚═════╝╚═╝  ╚═╝╚═╝  ╚═╝╚═╝  ╚═╝ ║
      ║                                                            ║
      ║               ██████╗ ██████╗ ██████╗ ███████╗             ║
      ║              ██╔════╝██╔═══██╗██╔══██╗██╔════╝             ║
      ║              ██║     ██║   ██║██║  ██║█████╗               ║
      ║              ██║     ██║   ██║██║  ██║██╔══╝               ║
      ║              ╚██████╗╚██████╔╝██████╔╝███████╗             ║
      ║               ╚═════╝ ╚═════╝ ╚═════╝ ╚══════╝             ║
      ║                                                            ║
      ║       🔥 Golden fire → mithril code. Ready to forge.       ║
      ║                                                            ║
      ║                                                            ║
      ║                                                            ║
      ╚════════════════════════════════════════════════════════════╝
    EOS
      .then { |box| box + color_fix }
  end

  # The commands that set GNU screen and tmux up for 24-bit color, when
  # they need it (D83), from `telchar color-fix`. Caveats are worked out in
  # brew's own process, not the build sandbox, so it can read your home
  # folder; it's given your PATH (HOMEBREW_PATH), since brew's own leaves
  # out where screen and tmux usually are. Nothing when it can't run.
  def color_fix
    exe = opt_bin/"telchar"
    return "" unless exe.executable?

    path = ENV.fetch("HOMEBREW_PATH", ENV.fetch("PATH", ""))
    out = Utils.popen_read({ "PATH" => path }, exe.to_s, "color-fix", err: File::NULL)
    $CHILD_STATUS.success? ? out : ""
  rescue StandardError
    ""
  end

  test do
    assert_match version.to_s, shell_output("#{bin}/telchar --version")
  end
end
