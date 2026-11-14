# A local signed build (macOS)

[Documentation](../README.md) · Related: [Releases](releases.md)

This guide makes **"rbxport local"**: a built, signed copy of your own checkout
for daily use. It is signed with a code-signing certificate you make yourself,
so you need no Apple Developer ID. The plan behind it is
`docs/plans/music-app-live-link.md` §9.13, "Phase P4b-3".

## Why the build is made this way

- **A certificate of your own keeps Music's permission across rebuilds.**
  macOS remembers Automation (Apple Events to Music) and Media Library grants by
  the app's *designated requirement*: its identifier plus the certificate that
  signed it. Every build signed with the same certificate has the same
  requirement, so the grant is kept. An ad-hoc signature (`codesign -s -`) has
  a requirement of `cdhash H"…"`, which changes with every build, and so macOS
  asks again after each one.
- **It has its own identifier, `com.rbxport.app.local`, and its own name.**
  The released rbxport in `/Applications` uses `com.rbxport.app`, signed with
  the release Developer ID. If both apps had the same identifier, macOS would
  treat them as one app with two different requirements, and each launch of one
  would undo the other's grant. The local build is named "rbxport local.app",
  so copying it to `/Applications` never replaces the released app.
- **It never updates itself.** The released app downloads updates and swaps
  itself for them without asking. If the local build did that, a release would
  replace your build: without its changes, and signed with another certificate.
  Any build whose identifier is not `com.rbxport.app` refuses update checks
  (`local_build_refusal` in `src-tauri/src/update.rs`). It never contacts the
  download server.

All of this is in `src-tauri/tauri.local.conf.json`, which
`corepack pnpm build:local` merges over `tauri.conf.json`. It also builds only
the `.app`: no DMG, and no update archive, which would need the release's
private key.

## 1. Make the certificate (once)

Do these steps yourself in Keychain Access.

1. Open **Keychain Access**. Choose **Keychain Access › Certificate Assistant ›
   Create a Certificate…**.
2. Fill in the first page:
   - **Name:** `rbxport local`. Use exactly this name: the build looks for it.
   - **Identity Type:** Self Signed Root.
   - **Certificate Type:** Code Signing.
   - Tick **Let me override defaults**.
3. Click **Continue**. On the page with **Validity Period (days)**, enter
   `7300` (20 years). A new certificate means a new designated requirement, and
   so new Automation and Media Library prompts. A long validity avoids that.
4. Click **Continue** through the remaining pages and keep their defaults.
   When asked where to put the certificate, choose the **login** keychain.
   Click **Create**, then **Done**.

## 2. Trust it for code signing (once)

1. In Keychain Access, select the **login** keychain and the **My Certificates**
   tab, and double-click **rbxport local**.
2. Open **Trust**. Set **Code Signing** to **Always Trust**. Leave the other
   settings as they are.
3. Close the window and enter your password when macOS asks.

## 3. Check the identity (once)

```sh
security find-identity -v -p codesigning
```

The list must include a line like this one:

```text
  1) 0123456789ABCDEF0123456789ABCDEF01234567 "rbxport local"
     1 valid identities found
```

If "rbxport local" is missing, run `security find-identity -p codesigning`
(without `-v`). An entry marked `CSSMERR_TP_NOT_TRUSTED` means step 2 did not
take: open the certificate's Trust settings again.

The 40-digit hex on that line is the certificate's SHA-1. Step 6 compares
against it.

## 4. Build

From the repository root, in your own Terminal, with cargo and Node on your
`PATH`:

```sh
corepack pnpm build:local
```

- **The first build asks for the key.** A keychain prompt says that `codesign`
  wants to use the key "rbxport local". Enter your login password and click
  **Always Allow**, so later builds don't ask.
- **The app is at** `target/release/bundle/macos/rbxport local.app`.
- **Always build with `build:local`.** It sets the signing identity itself. A
  plain `APPLE_SIGNING_IDENTITY="rbxport local" corepack pnpm tauri build`
  stops at the update archive ("A public key has been found, but no private
  key"), and the `.app` it leaves has the release identifier and updates
  itself. Don't use that app.
- **Unset other signing variables first.** `APPLE_SIGNING_IDENTITY` overrides
  the overlay's identity, and with `APPLE_ID`, `APPLE_PASSWORD` or
  `APPLE_API_*` set the build tries to notarize, which fails with a self-made
  certificate.

## 5. Install and run

1. **Copy it** to `/Applications`. The name differs from the released app's,
   so nothing is replaced:

   ```sh
   rm -rf "/Applications/rbxport local.app"
   ditto "target/release/bundle/macos/rbxport local.app" "/Applications/rbxport local.app"
   ```

   Quit "rbxport local" first. Removing the old copy keeps files left from an
   older build from breaking the new one's signature. It doesn't affect the
   grant, which follows the designated requirement, not the path.
2. **Run only one rbxport at a time.** The released app, the dev app
   (`corepack pnpm dev`) and the local build all use the same data in
   `~/Library/Application Support/rbxport/backups`: the backups, the Music
   journal, and `music-link/link.json`. Nothing stops two of them editing at
   once yet.
3. **Launch it with `open` or from Finder**, never by running
   `Contents/MacOS/…` from Terminal. A process started from Terminal counts as
   part of Terminal, so its Apple Events would use, and be granted as,
   Terminal's Automation permission instead of the app's own.
   - To keep rekordbox writes off while you try a new build, as with the dev
     app, pass `RBXPORT_TEST=1`. It takes effect only if the app isn't already
     running:

     ```sh
     open --env RBXPORT_TEST=1 -a "/Applications/rbxport local.app"
     ```

4. **Expect the first-run prompts.** The local build is a new app to macOS:
   - **Its preferences start fresh**, because the window's settings are kept
     per app. Turn on View › Layout › Media Browser › iTunes, then choose the
     playlists again in Choose Playlists. The Send edits switches, holds and
     passed versions are in `link.json`, which all three apps share.
   - **Media Library prompt:** "rbxport local" asks to access your music
     library. It appears when the iTunes section first reads Music's library.
     Allow it.
   - **Automation prompt:** "rbxport local" asks to control "Music". It
     appears at the first Apple Event to Music, such as the first edit, check
     or backup with editing on. Click **Allow**.

## 6. Check that the grant survives a rebuild

Do this after the first grant, and again whenever the build setup changes.

1. **Check the signature:**

   ```sh
   APP="/Applications/rbxport local.app"
   codesign --verify --strict --verbose=2 "$APP"
   codesign -dv --verbose=2 "$APP" 2>&1 | grep -E "^(Identifier|Authority|CodeDirectory)"
   codesign -d --entitlements - "$APP" 2>&1 | grep automation
   ```

   - `--verify` should say "valid on disk" and "satisfies its Designated
     Requirement".
   - Expect `Identifier=com.rbxport.app.local` and `Authority=rbxport local`.
   - The `CodeDirectory` line must show `flags=0x10000(runtime)`, the hardened
     runtime.
   - The entitlements must include `com.apple.security.automation.apple-events`.
     Without it, the hardened runtime refuses every Apple Event.
2. **Read the designated requirement and keep a copy:**

   ```sh
   codesign -dr - "$APP" 2>&1 | grep designated | tee ~/rbxport-local-dr.txt
   ```

   It must look like one of these, where the hex is the certificate's SHA-1
   from step 3:

   ```text
   designated => identifier "com.rbxport.app.local" and certificate leaf = H"0123…4567"
   designated => identifier "com.rbxport.app.local" and certificate root = H"0123…4567"
   ```

   If it says `cdhash H"…"` instead, the app was signed ad hoc, and macOS will
   ask again after every build. Check step 3 and rebuild.
3. **Rebuild** (step 4), copy it again (step 5), and compare:

   ```sh
   codesign -dr - "$APP" 2>&1 | grep designated | diff - ~/rbxport-local-dr.txt && echo "same requirement"
   ```

   "same requirement" means the grant carries over.
4. **Confirm it in the app.** Open the rebuilt app and run something that
   sends Music an Apple Event: an edit with editing on, or *Check Sending to
   Music…* in the iTunes section's context menu. No Automation prompt should
   appear. In System Settings ›
   Privacy & Security › Automation, "rbxport local" should be listed once, with
   Music switched on.

If macOS asks again after a rebuild, the requirement changed. The usual causes:
a new certificate was made, the identifier in `tauri.local.conf.json` changed,
or the build was signed ad hoc because the identity wasn't found.

## Troubleshooting

- **`errSecInternalComponent` from `codesign`.** The keychain is locked, or
  the build was run over SSH, where the keychain can't ask. Build in your own
  Terminal while logged in at the Mac.
- **`codesign` reports no identity or more than one.** Make sure exactly one
  certificate is named "rbxport local" (step 3). An old one left over from a
  test run makes the name ambiguous; delete it in Keychain Access.
- **You want to remove a grant.** System Settings › Privacy & Security ›
  Automation, switch off Music under "rbxport local". Or, in Terminal:
  `tccutil reset AppleEvents com.rbxport.app.local`, which removes the app's
  Automation grants only.
