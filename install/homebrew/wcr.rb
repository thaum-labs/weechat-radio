class Wcr < Formula
  desc "WeeChat Radio — chat over internet and HF/VHF"
  homepage "https://weechatradio.com"
  version "1.1.0"
  license "Apache-2.0"

  on_macos do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.1.0/wcr-macos-x86_64.tar.gz"
      sha256 "8dcaeca8f915948e7e825b5b2eca1d0da23d58353a16774ec4da85a385f99775"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.1.0/wcr-macos-aarch64.tar.gz"
      sha256 "dec76cd9278d7c833246cb988c657b665c56b384d0bddecda02d671763b2f477"
    end
  end

  on_linux do
    on_intel do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.1.0/wcr-linux-x86_64.tar.gz"
      sha256 "c44318fac66fe05e2362e132ae44878a6c41b1978eb2fc1aa5e93124f086b2e7"
    end
    on_arm do
      url "https://github.com/thaum-labs/weechat-radio/releases/download/v1.1.0/wcr-linux-aarch64.tar.gz"
      sha256 "5745568839f6249f7685d2f269b088db791cb2938b695c40b46b8bdab50c37c2"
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
