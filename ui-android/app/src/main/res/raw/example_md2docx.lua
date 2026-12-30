-- md2docx.lua — Markdown to .docx with a verified typographic pass.
-- usage: lua path=Scripts/md2docx.lua args={"Documents/report.md", "Documents/report.docx"}
--
-- from_markdown already writes an A4 page with a 12 pt East Asian body, 1.5 line
-- spacing and single-spaced headings. This example shows how to inspect that
-- baseline, change the East Asian face, and patch one style while checking that
-- every substitution actually fired.

local inpath = arg[1]
if not inpath then
  print("usage: lua path=Scripts/md2docx.lua args={input.md, output.docx?}")
  return
end
local outpath = arg[2] or (inpath:gsub("%.md$", "") .. ".docx")

local markdown = ws.read(inpath)
-- from_markdown never overwrites, so remove an old output before re-running.
if ws.exists(outpath) then ws.delete(outpath) end
local document = docx.from_markdown(outpath, markdown)

local checks = {}
local function check(name, ok, detail)
  checks[#checks + 1] =
    (ok and "ok   " or "FAIL ") .. name .. (detail and (" (" .. detail .. ")") or "")
end

-- One exact, plain find/replace; returns the new text and the hit count.
local function sub1(text, old, new)
  local first, last = text:find(old, 1, true)
  if not first then return text, 0 end
  return text:sub(1, first - 1) .. new .. text:sub(last + 1), 1
end

-- A style block is anchored at its own opening tag, never at a character offset.
local function style_pattern(id)
  return '<w:style[^>]-w:styleId="' .. id .. '".-</w:style>'
end

local styles = document:read("word/styles.xml")

-- 1) East Asian face: 等线 is a common choice for Chinese documents.
local replaced
styles, replaced = styles:gsub('w:eastAsia="Microsoft YaHei"', 'w:eastAsia="等线"')
check("east Asian face -> 等线", replaced > 0, tostring(replaced) .. " runs")

-- 2) Verify the baseline that from_markdown wrote.
local normal = styles:match(style_pattern("Normal"))
check("Normal style exists", normal ~= nil)
check("body is 12 pt", normal ~= nil and normal:find('<w:sz w:val="24"/>', 1, true) ~= nil)
-- Body spacing lives in <w:docDefaults><w:pPrDefault>, not in Normal: anchor the
-- check there, or a global search finds the default and proves nothing.
local defaults = styles:match("<w:pPrDefault>.-</w:pPrDefault>")
check(
  "body is 1.5 line spaced (docDefaults)",
  defaults ~= nil and defaults:find('w:line="360"', 1, true) ~= nil
)

-- Lists are real Word numbering, so Word owns the markers.
check("lists use numbering", document:read("word/numbering.xml"):find('w:numId="1"', 1, true) ~= nil)

-- 3) Give Heading1 a little more room and confirm the patch fired.
local heading1 = styles:match(style_pattern("Heading1"))
local heading_hit = 0
if heading1 then
  local updated, hits = heading1:gsub(
    '<w:spacing[^>]-/>',
    '<w:spacing w:before="400" w:after="200" w:line="240" w:lineRule="auto"/>')
  if hits > 0 then styles, heading_hit = sub1(styles, heading1, updated) end
end
check("Heading1 spacing patched", heading_hit > 0)
document:write("word/styles.xml", styles)

local body = document:read("word/document.xml")
check("A4 page", body:find('w:w="11906"', 1, true) ~= nil)
check("A4 margins", body:find('w:left="1800"', 1, true) ~= nil)

print("saved:", document:save())
for _, line in ipairs(checks) do print("  " .. line) end
