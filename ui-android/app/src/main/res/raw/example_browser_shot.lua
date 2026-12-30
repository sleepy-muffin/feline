-- browser_shot.lua : open a page and capture it, then look at the picture.
-- Usage: lua path=browser_shot.lua args={"https://example.com"}
--
-- A page that is still loading raises from browser.open; the app keeps loading it,
-- so a second run reads it. The capture is a real file in the workspace, which is
-- why the standard `view_picture` tool can crop it for small text.

local url = arg[1] or "https://example.com"

local ok, text = pcall(browser.open, url)
print(ok and text or ("open: " .. text))

local page = browser.shot("Pictures/Browser/page.jpg", { max = 1280, quality = 80 })
print("saved", page.path, page.bytes, page.width, page.height)
print("look at it with view_picture, path =", page.path)
