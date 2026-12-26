# Written by packaging/agentkeys/render.sh on every release. Do not edit.
cask "agentkeys" do
  version "0.1.9"
  sha256 "89dc2e1ac8cbb0446fcefbd50c0fc0606fbd62be3b5b0a857915a77ff97c5b2f"

  url "https://github.com/RitoGamingPLZ/agentkeys/releases/download/app-v#{version}/agentkeys-macos-arm64.dmg"
  name "agentkeys"
  desc "Decide which AI agent may use which of your API keys"
  homepage "https://github.com/RitoGamingPLZ/agentkeys"

  depends_on arch: :arm64
  depends_on macos: :big_sur

  app "agentkeys.app"

  uninstall quit: "dev.agentkeys.app"

  zap trash: [
    "~/Library/Application Support/agentkeys",
    "~/Library/Caches/dev.agentkeys.app",
    "~/Library/LaunchAgents/agentkeys.plist",
    "~/Library/WebKit/dev.agentkeys.app",
  ]

  caveats <<~EOS
    agentkeys is not signed or notarized by Apple yet, so macOS blocks the
    first start. Either open it once, then go to System Settings > Privacy &
    Security and click "Open Anyway", or run:

      xattr -dr com.apple.quarantine /Applications/agentkeys.app

    Only do this if you trust this download.
  EOS
end
