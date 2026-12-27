#!/bin/sh
# Remove RustTouch from the system (RustTV is left alone). Keeps your settings in ~/.config/rusttouch
# and your login items in ~/.config/autostart (GNOME uses those too).
# Leaves apt packages and a source-built gtk4-layer-shell alone.
set -e
echo "Removing RustTouch (asks for sudo)..."
sudo rm -f \
  /usr/local/bin/rusttouch \
  /usr/local/bin/rusttouch-settings \
  /usr/local/bin/rusttouch-session \
  /usr/local/bin/rusttouch-shell \
  /usr/share/wayland-sessions/rusttouch.desktop \
  /usr/local/share/applications/rusttouch-settings.desktop \
  /usr/local/share/applications/dev.rusttouch.Settings.desktop \
  /usr/local/share/icons/hicolor/scalable/apps/dev.rusttouch.Settings.svg \
  /usr/local/share/icons/hicolor/48x48/apps/dev.rusttouch.Settings.png \
  /usr/local/share/icons/hicolor/64x64/apps/dev.rusttouch.Settings.png \
  /usr/local/share/icons/hicolor/128x128/apps/dev.rusttouch.Settings.png \
  /usr/local/share/icons/hicolor/256x256/apps/dev.rusttouch.Settings.png \
  /etc/pam.d/rusttouch \
  /etc/systemd/logind.conf.d/rusttouch.conf \
  /etc/xdg/xdg-desktop-portal/rusttouch-portals.conf \
  /usr/local/lib/systemd/user/rusttouch-session.target \
  /etc/udev/rules.d/70-rusttouch-buttons.rules
sudo rm -rf /usr/local/share/rusttouch
# (the copy of gtk4-layer-shell a downloaded release brought: RustTV uses it too)
[ -e /usr/local/bin/rusttv ] || sudo rm -rf /usr/local/lib/rusttouch
# The icon cache still listing the icon just removed makes GTK look for a
# file that's gone (the Settings icon shows as unknown, even after
# installing the .deb): mark it out of date and make it again.
if [ -d /usr/local/share/icons/hicolor ]; then
  sudo touch /usr/local/share/icons/hicolor
  sudo gtk-update-icon-cache -f -t /usr/local/share/icons/hicolor 2>/dev/null ||
    sudo gtk4-update-icon-cache -f -t /usr/local/share/icons/hicolor 2>/dev/null ||
    sudo rm -f /usr/local/share/icons/hicolor/icon-theme.cache
fi
sudo udevadm control --reload-rules 2>/dev/null || true
echo "RustTouch removed. Settings are still in ~/.config/rusttouch (delete it to start fresh)."
