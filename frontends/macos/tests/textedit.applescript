-- Explicitly run only in a dedicated test login with Tsugu selected.
-- Never reads existing documents, changes input sources or accesses the clipboard.
on pressKey(codeNumber, modifierMode, expectedWindow)
    tell application "TextEdit"
        if (count of documents) is not 1 then error "Unexpected document count"
        if (id of front window) is not expectedWindow then error "Unexpected document"
    end tell
    tell application "System Events"
        if not (frontmost of process "TextEdit") then error "Unexpected frontmost application"
        set focusItem to value of attribute "AXFocusedUIElement" of process "TextEdit"
        if (role of focusItem) is not "AXTextArea" then error "Text area is not focused"
        if modifierMode is "mode" then
            key code codeNumber using {control down, shift down}
        else if modifierMode is "upper" then
            key code codeNumber using {shift down}
        else
            key code codeNumber
        end if
    end tell
    delay 0.08
end pressKey

tell application "TextEdit"
    if (count of documents) is not 0 then error "Close existing documents before this trial"
    set scratch to make new document
    activate
    set expectedWindow to id of front window
end tell

delay 0.5
my pressKey(38, "mode", expectedWindow)
-- Hiragana, nihongo, conversion, commit.
repeat with k in {104, 45, 34, 4, 31, 45, 5, 31, 49, 36}
    my pressKey(contents of k, "plain", expectedWindow)
end repeat
delay 0.3
tell application "TextEdit"
    if (id of front window) is not expectedWindow then error "Unexpected document"
    if (text of scratch as string) is not "日本語" then error "Standard conversion mismatch"
end tell

-- Compose nigo, move left by one kana, insert hon, move right, convert.
-- Escape once cancels conversion. Escape again clears only marked text.
repeat with k in {45, 34, 5, 31, 123, 4, 31, 45, 124, 49, 53, 53}
    my pressKey(contents of k, "plain", expectedWindow)
end repeat
delay 0.3
tell application "TextEdit"
    if (id of front window) is not expectedWindow then error "Unexpected document"
    if (text of scratch as string) is not "日本語" then error "Cancellation changed committed text"
end tell

-- Repeat the middle insertion, then commit the reading without conversion.
repeat with k in {45, 34, 5, 31, 123, 4, 31, 45, 124, 36}
    my pressKey(contents of k, "plain", expectedWindow)
end repeat
delay 0.3
tell application "TextEdit"
    if (id of front window) is not expectedWindow then error "Unexpected document"
    if (text of scratch as string) is not "日本語にほんご" then error "Middle insertion or recovery mismatch"
end tell

-- SKK okuri, KaKu, commit.
my pressKey(1, "mode", expectedWindow)
my pressKey(40, "upper", expectedWindow)
my pressKey(0, "plain", expectedWindow)
my pressKey(40, "upper", expectedWindow)
my pressKey(32, "plain", expectedWindow)
my pressKey(36, "plain", expectedWindow)
delay 0.3
tell application "TextEdit"
    if (id of front window) is not expectedWindow then error "Unexpected document"
    if (text of scratch as string) is not "日本語にほんご書く" then error "SKK conversion mismatch"
    close scratch saving no
end tell
return "TextEdit smoke test passed"
