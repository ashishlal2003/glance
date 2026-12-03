# glance-bar

Run **Glance**, a tiny menu-bar app that shows your Claude Code usage and limits (unofficial), with one command:

```bash
npx glance-bar
```

The first run downloads the prebuilt app for your Mac (about 1.5 MB) from the matching
[GitHub release](https://github.com/ashishlal2003/glance/releases), checks it against the release's SHA-256
checksum, and starts it. It keeps running in your menu bar after the terminal closes.
Right-click the icon and tick **Launch at login** to have it start automatically.

```bash
npx glance-bar quit     # quit it
```

macOS only for now. Windows installers are on the release page.
Source, privacy details and limitations: https://github.com/ashishlal2003/glance
