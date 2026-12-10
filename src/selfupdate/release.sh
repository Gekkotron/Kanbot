# shellcheck shell=sh
set -eu
# Update from GitHub Releases: the install script puts the latest release in
# $KANBOT_INSTALL_DIR, then the background service is restarted if it is installed.
echo "update: installing the latest release into $KANBOT_INSTALL_DIR"
curl -fsSL "$KANBOT_INSTALL_URL" | sh
case "$(uname -s)" in
  Darwin)
    if [ -f "$HOME/Library/LaunchAgents/dev.kanbot.serve.plist" ]; then
      echo "update: restarting the service"
      launchctl kickstart -k "gui/$(id -u)/dev.kanbot.serve"
    else
      echo "update: no service installed; restart kanbot yourself"
    fi
    ;;
  Linux)
    if [ -f "$HOME/.config/systemd/user/kanbot.service" ]; then
      echo "update: restarting the service"
      systemctl --user restart kanbot.service
    else
      echo "update: no service installed; restart kanbot yourself"
    fi
    ;;
esac
