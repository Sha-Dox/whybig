# whybig

Disk tools tell you a folder is 40 GB. whybig also tells you what it is and whether you can delete it.

![Folders that can be cleaned up, with a treemap](https://raw.githubusercontent.com/Sha-Dox/whybig/main/screenshots/cleanup.png)

Try it on a made-up disk, without reading or deleting any of your files:

```
npx whybig --demo
```

Or install it:

```
npm install -g whybig
whybig            # your home folder
whybig ~/code     # another folder
```

Press `f` to see everything that can be cleaned up, `?` for details and `q` to quit.

Works on macOS. It also runs on Linux, but only the demo is worth trying there for now, because the rules are written for macOS.

Source and the full list of keys: https://github.com/Sha-Dox/whybig
