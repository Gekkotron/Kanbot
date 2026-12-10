# shellcheck shell=sh
set -eu
# Update from GitHub Releases: the install script puts the latest release in
# $KANBOT_INSTALL_DIR, then the background service is restarted if it is installed.
echo "update: installing the latest release into $KANBOT_INSTALL_DIR"
# Download first, run second: a pipeline's status is that of `sh`, which exits 0 on
# the empty input a failed download leaves, and the restart below would follow.
if ! installer=$(curl -fsSL "$KANBOT_INSTALL_URL"); then
  echo "update: cannot download $KANBOT_INSTALL_URL; nothing installed" >&2
  exit 1
fi
if [ -z "$installer" ]; then
  echo "update: $KANBOT_INSTALL_URL is empty; nothing installed" >&2
  exit 1
fi
printf '%s\n' "$installer" | sh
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
