# The task list with running spinners and activity sparklines.
Output docs/public/demo/task-list.gif

Set Shell bash
Set FontSize 14
Set Width 1200
Set Height 320
Set Framerate 12
Set TypingSpeed 60ms
Set Padding 10
Set Theme "Catppuccin Mocha"
Set CursorBlink false

Hide
Type "source /tmp/sakusen-demo/env.sh && cd /tmp/sakusen-demo/repo && clear"
Enter
# Lets the sparklines fill in.
Sleep 26s
Type "sakusen tui"
Enter
Sleep 1.5s
Show
Sleep 3s
Type "j"
Sleep 1.5s
Type "j"
Sleep 1.5s
Type "k"
Sleep 2s
Hide
Type "q"
