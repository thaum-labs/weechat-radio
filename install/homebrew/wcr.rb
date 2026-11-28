class Wcr < Formula
  desc "WeeChat Radio — chat over internet and HF/VHF"
  homepage "https://weechatradio.com"
  version "1.0.26"
  license "Apache-2.0"

  on_macos do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.26/wcr-macos-x86_64.tar.gz"
      sha256 "8206743c99a63670873a7f52095bba46a9185f9629da4a90693c045ed142ad36"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.26/wcr-macos-aarch64.tar.gz"
      sha256 "d09ed8312c756ea931f987374dab0bb427826721cebc05ac14886e6180de6791"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.26/wcr-linux-x86_64.tar.gz"
      sha256 "b8be2f537554dbcee40036db0d93df9d6cc3d7a13e8f33f9cf4b9cfcc78ef7d4"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.0.26/wcr-linux-aarch64.tar.gz"
      sha256 "124eb6553ecb481c927d54b976e7a877a3966439453d37983767a99feafc8313"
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
