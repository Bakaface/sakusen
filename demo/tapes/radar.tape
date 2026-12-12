# Hero clip: the :radar view with the seeded tasks as contacts.
Output docs/public/demo/radar.gif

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
# The gated task (#3) blinks once it is awaiting approval.
Type "demo_wait 3 awaiting-approval"
Enter
Wait+Screen@120s /\[demo ready\]/
Type "sakusen tui"
Enter
Sleep 1.5s
Type ":radar"
Enter
Sleep 0.5s
Show
Sleep 8s
Hide
Type "q"
Sleep 0.3s
Type "q"
