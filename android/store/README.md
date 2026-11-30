# Google Play store assets

- `icon-512.png`: the app icon, 512 x 512, 32-bit PNG. The launcher icon
  (`res/drawable/ic_launcher_*`) as the phone shows it.
- `feature-graphic-1024x500.png`: the feature graphic.
- `screenshots/`: phone screenshots, 1080 x 2160 (Play takes no more than
  2:1). Made by `StoreShotsTest`; run the android workflow by hand on a
  branch (Actions > android > Run workflow) and it commits them here.
- `listing.md`: short and full description drafts.

The icon and feature graphic are drawn from `src/` with the preinstalled
Playwright: `node src/render.js "$PWD/src" "$PWD"` from this folder (the icon
then needs saving as RGBA, which Play asks for).
