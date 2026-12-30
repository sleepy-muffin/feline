-- image_resize.lua — resize a picture and export copies as PNG or JPEG.
-- usage: lua path=Scripts/image_resize.lua args={"Documents/photo.png", "320", "Documents/photo-small.jpg"}
--
-- image.open decodes a workspace PNG/JPEG. resize(width, nil) keeps the aspect
-- ratio; giving both sides is an exact stretch. save picks PNG or JPEG from the
-- path's extension (or the format option).

local source = arg[1] or "Documents/photo.png"
local width = tonumber(arg[2] or "320")
local target = arg[3] or "Documents/photo-small.jpg"

local picture = image.open(source)
local original = picture:size()
print("source:", original.width .. "x" .. original.height, original.format)

-- One side missing: the other follows the source ratio.
local thumb = picture:resize(width, nil, { filter = "lanczos3" })
print("thumb:", thumb:size().width .. "x" .. thumb:size().height)
print("saved:", thumb:save(target))

-- Both sides given: an exact stretch, useful when the destination cell is fixed.
local square = picture:resize(160, 160, { filter = "bilinear" })
print("square:", square:save("Documents/photo-square.png"))

-- crop(x, y, width, height) cuts a window out first. A nil side runs to the
-- edge, and a side too large stops at the edge instead of failing.
local cut = picture:crop(8, 4, 16, nil)
print("cut:", cut:size().width .. "x" .. cut:size().height)
print("cropped:", cut:save("Documents/photo-cut.png"))
