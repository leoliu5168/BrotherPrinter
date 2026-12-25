// Applies our settings to the Android project that `tauri android init` generates.
// Safe to run any number of times. Everything that a library can declare by itself (permissions,
// file types, the share provider) is in the manifest of tauri-plugin-bp-device instead.
import { cpSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

const tauri = fileURLToPath(new URL('../app/src-tauri/', import.meta.url));
const app = process.argv[2] ?? `${tauri}gen/android/app/`;
const main = `${app}/src/main`;
if (!existsSync(`${app}/build.gradle.kts`)) throw new Error(`no Android project at ${app}: run "tauri android init" first`);

function edit(file, ...changes) {
  const before = readFileSync(file, 'utf8');
  let after = before;
  for (const [what, pattern, replacement] of changes) {
    if (!pattern.test(after)) throw new Error(`${file}: "${what}" not found, the Tauri template has changed`);
    after = after.replace(pattern, replacement);
  }
  if (after !== before) writeFileSync(file, after);
}

// 36, not the template's 37: from 37 on Android cuts an app off from the local network, where
// the printer is, until the user grants one more permission.
edit(
  `${app}/build.gradle.kts`,
  ['compileSdk', /compileSdk = \d+/, 'compileSdk = 36'],
  ['targetSdk', /targetSdk = \d+/, 'targetSdk = 36'],
);

// Every change that would otherwise throw the activity away and with it the page and the scans in
// it: font and display size, a new wallpaper (assetsPaths: it brings new system colours), a
// keyboard that is connected, another SIM card.
const survived = [
  'mcc', 'mnc', 'locale', 'layoutDirection', 'touchscreen', 'keyboard', 'keyboardHidden', 'navigation', 'orientation',
  'screenLayout', 'screenSize', 'smallestScreenSize', 'density', 'uiMode', 'colorMode', 'fontScale', 'fontWeightAdjustment',
  'grammaticalGender', 'assetsPaths',
];
edit(`${main}/AndroidManifest.xml`, [
  'configChanges',
  /android:configChanges="([^"]*)"/,
  (_, list) => `android:configChanges="${[...new Set([...list.split('|'), ...survived])].join('|')}"`,
]);

// The colours of the first screen, so that nothing flashes while the page loads.
const theme = (background) => `<resources>
    <style name="Theme.swiftprint" parent="Theme.Material3.DayNight.NoActionBar">
        <item name="android:windowBackground">${background}</item>
        <item name="android:windowSplashScreenBackground" xmlns:tools="http://schemas.android.com/tools" tools:targetApi="31">${background}</item>
    </style>
</resources>
`;
for (const [folder, colour] of [['values', '#F6F7F6'], ['values-night', '#1D2223']]) {
  edit(`${main}/res/${folder}/themes.xml`, ['theme', /<style name="Theme\.swiftprint"/, '$&']);
  writeFileSync(`${main}/res/${folder}/themes.xml`, theme(colour));
}

cpSync(`${tauri}icons/android`, `${main}/res`, { recursive: true });
console.log('Android project is up to date.');
