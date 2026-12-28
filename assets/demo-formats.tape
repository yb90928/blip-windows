# Records --simple, --csv, and --json outputs in one clean GIF.
# Run via ./assets/record.sh (privacy mode redacts PII).
#
#   vhs assets/demo-formats.tape

Output assets/demo-formats.gif

Set Shell "bash"
Set FontFamily "JetBrainsMono Nerd Font"
Set FontSize 14
Set Framerate 20
Set Width 1280
Set Height 720
Set Padding 18
Set Margin 18
Set MarginFill "#0b0e14"
Set BorderRadius 12
Set WindowBar Colorful
Set WindowBarSize 36
Set Theme { "name": "blip-dark", "background": "#131722", "foreground": "#d0d0d0", "cursor": "#5fafd7", "black": "#1d2230", "red": "#d78787", "green": "#87d787", "yellow": "#d7af5f", "blue": "#5fafd7", "magenta": "#af87d7", "cyan": "#7dcfff", "white": "#d0d0d0", "brightBlack": "#565f89", "brightRed": "#e09a9a", "brightGreen": "#9be09b", "brightYellow": "#e0be78", "brightBlue": "#7dcfff", "brightMagenta": "#c2a1e3", "brightCyan": "#9adfff", "brightWhite": "#e4e4e4" }
Set TypingSpeed 30ms
Set PlaybackSpeed 2.5

Hide
Type 'export PATH="$PWD/target/release:$PATH" PS1="❯ " && clear'
Enter
Sleep 400ms
Show

Type "blip --simple --duration 4 --no-save"
Enter
Sleep 18s

Type "blip --csv --duration 4 --no-save --privacy"
Enter
Sleep 18s

Type "blip --json --duration 4 --no-save --privacy | head -n 20"
Enter
Sleep 18s

Sleep 6s
