# Records the headless CLI mode for the README. Run via ./assets/record.sh
# (privacy mode keeps real ISP/IP/interface out of the published GIF).
#
#   vhs assets/demo-cli.tape

Output assets/demo-cli.gif

Set Shell "bash"
Set FontFamily "JetBrainsMono Nerd Font"
Set FontSize 14
Set Framerate 20
Set Width 1280
Set Height 820
Set Padding 16
Set Margin 16
Set MarginFill "#0b0e14"
Set BorderRadius 12
Set WindowBar Colorful
Set WindowBarSize 36
Set Theme { "name": "blip-dark", "background": "#131722", "foreground": "#d0d0d0", "cursor": "#5fafd7", "black": "#1d2230", "red": "#d78787", "green": "#87d787", "yellow": "#d7af5f", "blue": "#5fafd7", "magenta": "#af87d7", "cyan": "#7dcfff", "white": "#d0d0d0", "brightBlack": "#565f89", "brightRed": "#e09a9a", "brightGreen": "#9be09b", "brightYellow": "#e0be78", "brightBlue": "#7dcfff", "brightMagenta": "#c2a1e3", "brightCyan": "#9adfff", "brightWhite": "#e4e4e4" }
Set TypingSpeed 35ms
Set PlaybackSpeed 1.75

Hide
Type 'export PATH="$PWD/target/release:$PATH" PS1="❯ " && clear'
Enter
Sleep 400ms
Show

Type "blip --cli --bufferbloat --privacy --no-save --no-update-check"
Enter

# Live ping -> ICMP -> 12s download soak -> 12s upload soak -> crisp BLIP SUMMARY box.
Sleep 36s
Sleep 6s
