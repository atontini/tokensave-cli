class Tokensave < Formula
  desc "Code intelligence tool that builds semantic knowledge graphs from source code"
  homepage "https://github.com/tokensave-dev/tokensave"
  url "https://github.com/tokensave-dev/tokensave/archive/refs/tags/v7.19.1.tar.gz"
  sha256 "5f99841d9969b3e7d4f121a64742859d980cfc698e05191a9e78ec2b83e60f6e"
  license "MIT"

  bottle do
    root_url "https://github.com/tokensave-dev/tokensave/releases/download/v7.19.1"
    sha256 cellar: :any_skip_relocation, arm64_sequoia: "aebdc47f15195227ad6023189f3796defc41e0ad9a57cd114c98a590700d1020"
    sha256 cellar: :any_skip_relocation, x86_64_linux: "d3926133528a820c4acfa5b601e04637cda73a529d5ea7ebecbd697ee7fb2b2c"
  end

  depends_on "rust" => :build

  def install
    system "cargo", "install", *std_cargo_args
  end

  test do
    system "#{bin}/tokensave", "--help"
  end
end
