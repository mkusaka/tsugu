-- Explicitly run only in a dedicated test login with Tsugu selected.
-- Never reads existing documents, changes input sources or accesses the clipboard.
on pressKey(codeNumber)
    tell application "System Events"
        if not (frontmost of process "TextEdit") then error "Unexpected frontmost application"
        key code codeNumber
    end tell
    delay 0.08
end pressKey

tell application "TextEdit"
    activate
    set scratch to make new document
end tell

delay 0.5
tell application "System Events"
    if not (frontmost of process "TextEdit") then error "TextEdit is not focused"
    key code 38 using {control down, shift down}
end tell

-- Hiragana, nihongo, conversion, commit.
repeat with k in {104, 45, 34, 4, 31, 45, 5, 31, 49, 36}
    my pressKey(contents of k)
end repeat
delay 0.3
tell application "TextEdit"
    if (text of scratch as string) is not "日本語" then error "Standard conversion mismatch"
end tell

-- SKK okuri, KaKu, commit.
tell application "System Events"
    if not (frontmost of process "TextEdit") then error "TextEdit is not focused"
    key code 1 using {control down, shift down}
    delay 0.1
    key code 40 using {shift down}
end tell
my pressKey(0)
tell application "System Events"
    if not (frontmost of process "TextEdit") then error "TextEdit is not focused"
    key code 40 using {shift down}
end tell
my pressKey(32)
my pressKey(36)
delay 0.3
tell application "TextEdit"
    if (text of scratch as string) is not "日本語書く" then error "SKK conversion mismatch"
    close scratch saving no
end tell
return "TextEdit smoke test passed"
