# Security

Xiu is an alpha. Only the newest version gets fixes.

Please report a security fault in private: on the page of the repository on GitHub choose **Security**, then **Report a
vulnerability**. Do not open a public issue for it. Say what `liminal-xiu --version` prints, your system, and how to see
the fault, best with a small file or script that shows it.

What counts, for example:

- text that a program prints, or a file that is only shown, runs a command, reads the clipboard, or writes to it without
  your permission,
- a link opens something other than what Xiu shows, or runs a file,
- another account of the computer can give commands to your window or read your settings,
- a local HTML page reaches the network or files outside its own folder,
- an SSH tab goes on after a changed host key, or sends variables of your computer to the server.

Not a fault: a program that you start in a tab can do all that you can do. It also sees the variables that Xiu was
started with, keys and tokens among them, as in other terminals. A program of your own account can give commands to your
window through `xiu`.

HTML pages are meant for files that you trust.
