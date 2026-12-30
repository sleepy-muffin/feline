-- slides_to_pptx.lua — Markdown-ish text to a .pptx deck.
-- usage: lua path=Scripts/slides_to_pptx.lua args={"Documents/talk.md", "Documents/talk.pptx"}
--
-- Slides are separated by blank lines. The first line of each block is the title
-- (leading '#' marks are stripped); later lines are the body.

local inpath = arg[1]
if not inpath then
  print("usage: lua path=Scripts/slides_to_pptx.lua args={input.md, output.pptx?}")
  return
end
local outpath = arg[2] or (inpath:gsub("%.md$", "") .. ".pptx")

local text = ws.read(inpath)
local slides = {}
local block = {}
for line in (text .. "\n"):gmatch("([^\n]*)\n") do
  line = line:gsub("\r$", "")
  if line == "" then
    if #block > 0 then
      slides[#slides + 1] = block
      block = {}
    end
  else
    block[#block + 1] = line
  end
end
if #block > 0 then slides[#slides + 1] = block end
if #slides == 0 then error("The input has no slides.") end

if ws.exists(outpath) then ws.delete(outpath) end
local deck = pptx.create(outpath)
for _, lines in ipairs(slides) do
  local title = (lines[1]:gsub("^#+%s*", ""))
  local body = {}
  for index = 2, #lines do body[#body + 1] = lines[index] end
  deck:add_slide(title, body)
end
print("saved:", deck:save(), #slides .. " slides")

-- Read it back, so the model can see the deck's titles and geometry.
local check = pptx.open(outpath)
print("verified:", #check:slides() .. " slides, first:", check:slides()[1].title)
