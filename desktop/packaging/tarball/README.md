# Tetheron for Linux

This tarball holds the desktop side of Tetheron for distributions without a
Debian package, such as Fedora and Arch Linux: the daemon `tetherd`, the app
`tether` and the command-line tool `tether-cli`. The end of the tarball's
name says which processor it is for: `x86_64` (Intel and AMD) or `aarch64`
(64-bit ARM). The install script refuses the wrong one. On Debian, Ubuntu
and Linux Mint, install the `.deb` from the
[releases page](https://github.com/tetheron/tetheron/releases).

1. Install what Tetheron needs.

   Fedora 40 or newer:

   ```sh
   sudo dnf install gtk4 libadwaita avahi android-tools pipewire pipewire-utils \
     wireplumber bluez gstreamer1-plugins-base gstreamer1-plugins-good \
     gstreamer1-plugins-bad-free gstreamer1-plugin-openh264
   ```

   Arch Linux:

   ```sh
   sudo pacman -S --needed gtk4 libadwaita avahi android-tools pipewire pipewire-audio \
     wireplumber bluez gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav
   sudo systemctl enable --now avahi-daemon.service bluetooth.service
   ```

2. Install Tetheron. The script checks the dependencies first and installs
   under `/usr/local`:

   ```sh
   sudo ./install.sh
   ```

3. Start the daemon as your own user:

   ```sh
   systemctl --user daemon-reload
   systemctl --user enable --now tetherd.service
   ```

To update, unpack the newer tarball and run `sudo ./install.sh` again. To
remove Tetheron, run `sudo /usr/local/bin/tether-uninstall`.
`./install.sh --help` lists the options.

The full guide, with the firewall and the optional packages, is
<https://tetheron.github.io/tetheron/how-to/install-desktop.html>.
