# Records the interactive TUI GIF + hero PNG screenshot for the README.
# Run via ./assets/record.sh so assets/demo.db is seeded first.
#
#   vhs assets/demo-tui.tape

Output assets/demo-tui.gif

Set Shell "bash"
Set FontFamily "JetBrainsMono Nerd Font"
Set FontSize 14
Set Framerate 20
Set Width 1320
Set Height 790
Set Padding 14
Set Margin 16
Set MarginFill "#0b0e14"
Set BorderRadius 12
Set WindowBar Colorful
Set WindowBarSize 36
Set Theme { "name": "blip-dark", "background": "#131722", "foreground": "#d0d0d0", "cursor": "#5fafd7", "black": "#1d2230", "red": "#d78787", "green": "#87d787", "yellow": "#d7af5f", "blue": "#5fafd7", "magenta": "#af87d7", "cyan": "#7dcfff", "white": "#d0d0d0", "brightBlack": "#565f89", "brightRed": "#e09a9a", "brightGreen": "#9be09b", "brightYellow": "#e0be78", "brightBlue": "#7dcfff", "brightMagenta": "#c2a1e3", "brightCyan": "#9adfff", "brightWhite": "#e4e4e4" }
Set TypingSpeed 35ms
Set PlaybackSpeed 1.8

Hide
Type 'export PATH="$PWD/target/release:$PATH"'
Enter
Type "blip --privacy --theme default --db assets/demo.db --no-update-check"
Enter
Sleep 2.5s
Show

Sleep 1.8s

# Run a bufferbloat soak test — live equalizer, progress bar, pinned row & braille trends.
Type "b"
Sleep 38s

# Capture the fresh v0.10.0 hero PNG once Run #10 settles at 100%.
Screenshot assets/demo-tui.png
Sleep 2s

# Inspect Run #10 Details (blip Score, Med/Mean/p95/Max/+Bloat, loaded jitter, App Readiness).
Enter
Sleep 5s

# Open two-step Export Preview, switch to all visible runs [2], and cycle CSV -> JSON -> Markdown.
Type "e"
Sleep 1s
Type "2"
Sleep 2.4s
Tab
Sleep 2.4s
Tab
Sleep 2.4s

# Close Export & Details modals.
Escape
Sleep 500ms
Escape
Sleep 600ms

# Quick peek at Server/Country picker ([G] + filter) and built-in themes ([C]).
Type "g"
Sleep 1s
Type "DE"
Sleep 2.2s
Escape
Sleep 500ms

Type "c"
Sleep 1.5s
Type "c"
Sleep 1.3s
Type "c"
Sleep 1.6s

Hide
Type "q"
Sleep 300ms
