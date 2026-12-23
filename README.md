# whybig

Disk tools tell you a folder is 40 GB. whybig also tells you what it is and whether you can delete it.

![Folders that can be cleaned up, with a treemap](screenshots/cleanup.png)

## Try it

If you have Node:

```
npx whybig --demo
```

Without it, on a Mac (Apple Silicon or Intel):

```
curl -L https://github.com/Sha-Dox/whybig/releases/latest/download/whybig-macos.tar.gz | tar xz
./whybig --demo
```

On Linux, only the demo is worth running for now, because the rules are written for macOS:

```
curl -L https://github.com/Sha-Dox/whybig/releases/latest/download/whybig-linux-x86_64.tar.gz | tar xz
./whybig --demo
```

There is a `linux-arm64` build too. All of them are on the [releases page](https://github.com/Sha-Dox/whybig/releases/latest).

`--demo` shows a made-up disk, so it never reads or deletes your files. Without it, whybig scans your home folder, or the folder you give it:

```
./whybig
./whybig ~/code
./whybig --plain ~/code     # print the result and exit
```

To build it yourself, install [Rust](https://rustup.rs) 1.88 or newer and run `cargo build --release`. The program ends up in `target/release`.

## Keys

| Key | |
| --- | --- |
| arrows, enter | move around, open a folder |
| `f` | everything on the disk that can be cleaned up |
| `?` | details, and a better way to clean it up if there is one |
| `d` | move to the Trash, after asking |
| `o` | show in Finder |
| tab | list, treemap or both |
| `q` | quit |

The mouse works too. Click a box to select it and click again to open it.

Before anything goes to the Trash, whybig says what you'd lose:

![Confirmation before moving Docker's data to the Trash](screenshots/trash.png)

## Labels

- **SAFE**: the tool that made it makes it again during normal use
- **CAREFUL**: you can delete it, but you lose something
- **KEEP**: personal files or something the system needs. whybig won't delete these
- **UNKNOWN**: not recognized, so it doesn't guess

A folder isn't SAFE because of its name alone. `node_modules` needs a `package.json` next to it and `target` needs a `Cargo.toml`, and neither counts inside an app or a hidden folder.

The rules are in [rules.txt](rules.txt), and adding one takes no code. They're built into the program, so rebuild after changing them.

## About the sizes

- Sizes are the space used on disk, so sparse files like Docker's aren't exaggerated.
- A file with several hard links counts once, in whichever folder was scanned first.
- APFS clones count in full each time, because macOS doesn't report the sharing cheaply. Deleting a clone can free less than shown.
- Other disks inside the scanned folder are skipped, and so are files that only exist in iCloud.
- macOS blocks some folders until your terminal has Full Disk Access. whybig says how many it couldn't read.

Made for macOS. The rules for other systems aren't written yet.

## License

[MIT](LICENSE)
