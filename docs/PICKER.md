# Picker mode

Stoa can run as a standalone file chooser. Picker invocations do not forward to
an already running browser: they own their process so the caller can read the
choice from stdout.

```sh
stoa --pick        # choose a file or folder
stoa --pick-dir    # choose a folder
```

The chosen absolute path is printed as the only stdout line, then Stoa exits.
Cancel exits without printing, so callers can test for empty output:

```sh
path=$(stoa --pick)
[ -n "$path" ] || exit 1
```

The optional first path argument still sets the starting folder:
`stoa --pick ~/Documents`.

This is the documented CLI integration path. Stoa does not install an
`org.freedesktop.impl.portal.FileChooser` backend: KDE's portal already
implements that interface, and replacing it would change the desktop's file
dialogs. Invoke `stoa --pick` directly from scripts or from an application that
accepts a custom chooser command.
