class Wcr < Formula
  desc "WeeChat Radio — chat over internet and HF/VHF"
  homepage "https://weechatradio.com"
  version "1.0.27"
  license "Apache-2.0"

  on_macos do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.27/wcr-macos-x86_64.tar.gz"
      sha256 "eb92139c5c6d50ba3d728e5201f6ab8f0d048a75b8f6227dd772dd5009ffd60a"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.27/wcr-macos-aarch64.tar.gz"
      sha256 "2b124447b177892c64f8247e086c43142184827181a0bd809011a4e2837e4f2b"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.27/wcr-linux-x86_64.tar.gz"
      sha256 "01019b6f4d6ae663bce78b073ae70b69f5d5edf903f4df3af38d8e0e3a49043c"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.27/wcr-linux-aarch64.tar.gz"
      sha256 "966cb97a295dd539ac1dd8fc9beda3907f91bbe07c85c2bf5c93ee8a6a58a9fb"
    end
  end

  def install
    bin.install "wcr"
    bin.install "wcr-gui" if File.exist?("wcr-gui")
    bin.install "modem73" if File.exist?("modem73")
    bin.install "radio.py"
  end

  def caveats
    <<~EOS
      Run `wcr setup` once, then `wcr gui` or `wcr tui`.
      Update sha256 lines in this formula after each tagged release (see release CI).
    EOS
  end

  test do
    system "#{bin}/wcr", "--version"
  end
end
