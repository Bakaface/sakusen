# Hero clip: the task list, task info, the composer and :radar in one session.
Output docs/public/demo/tour.gif

Set Shell bash
Set FontSize 14
Set Width 1200
Set Height 640
Set Framerate 12
Set TypingSpeed 60ms
Set Padding 10
Set Theme "Catppuccin Mocha"
Set CursorBlink false

Hide
Type "source /tmp/sakusen-demo/env.sh && cd /tmp/sakusen-demo/repo && clear"
Enter
# Lets the sparklines fill in; task #1 is still implementing.
Sleep 20s
Type "sakusen tui"
Enter
Sleep 1.5s
Show
Sleep 4s
Type "j"
Sleep 1.5s
Type "j"
Sleep 1.5s
Type "j"
Sleep 1.5s
Type "k"
Sleep 1.5s
Type "k"
Sleep 2s
# Opens task info a few seconds into #1's parallel review group.
Hide
Wait+Screen@90s /review +3.4 .*Add retry budget/
Sleep 5s
Type "/retry budget"
Enter
Sleep 0.5s
Enter
Sleep 0.5s
Show
Wait+Screen@40s /Step: +finalizing/
Sleep 2s
Type "q"
Sleep 1s
Type "n"
Sleep 0.5s
Type "Add a --json flag to sakusen tasks"
Sleep 0.5s
Enter
Sleep 4s
Type ":radar"
Enter
Sleep 6s
Hide
Type "q"
Sleep 0.3s
Type "q"
