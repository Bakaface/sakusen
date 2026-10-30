package service

import (
	"encoding/xml"
	"io"
	"regexp"
	"strings"
	"testing"
)

var entityRE = regexp.MustCompile(`&(amp|lt|gt|quot|apos|#[0-9]+|#x[0-9a-fA-F]+);`)

func testSpec() Spec {
	return Spec{
		Executable: "/Users/me/bin/sakusen",
		LogPath:    "/Users/me/.config/sakusen/daemon.log",
		WorkingDir: "/Users/me",
		Env:        []EnvVar{{"PATH", "/usr/bin:/bin"}, {"HOME", "/Users/me"}},
	}
}

func TestLaunchdPlistKeys(t *testing.T) {
	out := LaunchdPlist(testSpec())
	for _, want := range []string{
		"<key>Label</key>\n\t<string>com.bakaface.sakusen.daemon</string>",
		"<key>ProgramArguments</key>\n\t<array>\n\t\t<string>/Users/me/bin/sakusen</string>\n\t\t<string>daemon</string>\n\t\t<string>start</string>\n\t</array>",
		"<key>RunAtLoad</key>\n\t<true/>",
		"<key>KeepAlive</key>\n\t<true/>",
		"<key>ThrottleInterval</key>\n\t<integer>10</integer>",
		"<key>ExitTimeOut</key>\n\t<integer>60</integer>",
		"<key>StandardOutPath</key>\n\t<string>/Users/me/.config/sakusen/daemon.log</string>",
		"<key>StandardErrorPath</key>\n\t<string>/Users/me/.config/sakusen/daemon.log</string>",
		"<key>WorkingDirectory</key>\n\t<string>/Users/me</string>",
		"<key>EnvironmentVariables</key>\n\t<dict>\n\t\t<key>PATH</key>\n\t\t<string>/usr/bin:/bin</string>\n\t\t<key>HOME</key>\n\t\t<string>/Users/me</string>\n\t</dict>",
	} {
		if !strings.Contains(out, want) {
			t.Errorf("plist missing %q\n%s", want, out)
		}
	}
	if strings.Contains(out, "XDG_CONFIG_HOME") {
		t.Error("XDG_CONFIG_HOME present although not in spec")
	}
	assertWellFormed(t, out)
}

func TestLaunchdPlistEscapes(t *testing.T) {
	spec := testSpec()
	spec.Executable = `/Users/me/My Apps/sa&ku"sen<1>`
	spec.Env = append(spec.Env, EnvVar{"XDG_CONFIG_HOME", "/tmp/a&b"})
	out := LaunchdPlist(spec)
	assertWellFormed(t, out)
	if strings.Contains(entityRE.ReplaceAllString(out, ""), "&") {
		t.Errorf("raw & in output:\n%s", out)
	}
	for _, raw := range []string{"sa&ku", `"sen`, "<1>", "a&b"} {
		if strings.Contains(out, raw) {
			t.Errorf("unescaped %q in output", raw)
		}
	}
	if !strings.Contains(out, "<key>XDG_CONFIG_HOME</key>") {
		t.Error("XDG_CONFIG_HOME missing")
	}
	// The decoded executable round-trips exactly, spaces included.
	if !strings.Contains(decodedText(t, out), spec.Executable) {
		t.Errorf("executable %q not recoverable from plist", spec.Executable)
	}
}

func TestLaunchdPlistDeterministic(t *testing.T) {
	first := LaunchdPlist(testSpec())
	if first != LaunchdPlist(testSpec()) {
		t.Error("plist generation is not deterministic")
	}
}

func assertWellFormed(t *testing.T, doc string) {
	t.Helper()
	d := xml.NewDecoder(strings.NewReader(doc))
	d.Strict = true
	for {
		_, err := d.Token()
		if err == io.EOF {
			return
		}
		if err != nil {
			t.Fatalf("plist is not well-formed XML: %v\n%s", err, doc)
		}
	}
}

func decodedText(t *testing.T, doc string) string {
	t.Helper()
	d := xml.NewDecoder(strings.NewReader(doc))
	var b strings.Builder
	for {
		tok, err := d.Token()
		if err == io.EOF {
			return b.String()
		}
		if err != nil {
			t.Fatal(err)
		}
		if cd, ok := tok.(xml.CharData); ok {
			b.Write(cd)
			b.WriteByte('\n')
		}
	}
}
