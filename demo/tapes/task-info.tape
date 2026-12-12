# Task info with the workflow progress rail of a feature task.
Output docs/public/demo/task-info.gif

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
# Opens task info a few seconds into the parallel review group, so the clip
# shows the branches finishing and the join.
Type "demo_wait 1 'running +review'"
Enter
Wait+Screen@120s /\[demo ready\]/
Sleep 5s
Type "sakusen tui"
Enter
Sleep 1.5s
Show
Type "/retry budget"
Enter
Sleep 0.5s
Enter
Sleep 12s
Hide
Type "q"
Sleep 0.3s
Type "q"
