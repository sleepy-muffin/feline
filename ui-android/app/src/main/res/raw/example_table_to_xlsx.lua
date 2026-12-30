-- table_to_xlsx.lua — comma-separated text to .xlsx.
-- usage: lua path=Scripts/table_to_xlsx.lua args={"Documents/table.csv", "Documents/table.xlsx"}
--
-- Numbers become numeric cells, everything else becomes text. The first row is
-- bold as a header. This example splits on commas only; quoted fields are not
-- handled, so write a script with a real CSV reader if the data needs one.

local inpath = arg[1]
if not inpath then
  print("usage: lua path=Scripts/table_to_xlsx.lua args={input.csv, output.xlsx?}")
  return
end
local outpath = arg[2] or (inpath:gsub("%.csv$", "") .. ".xlsx")

local text = ws.read(inpath)
local rows = {}
for line in (text .. "\n"):gmatch("([^\n]*)\n") do
  line = line:gsub("\r$", "")
  if line ~= "" then
    local row = {}
    for cell in (line .. ","):gmatch("([^,]*),") do
      cell = cell:gsub("^%s+", ""):gsub("%s+$", "")
      row[#row + 1] = tonumber(cell) or cell
    end
    rows[#rows + 1] = row
  end
end
if #rows == 0 then error("The input has no rows.") end

if ws.exists(outpath) then ws.delete(outpath) end
local book = xlsx.create(outpath, rows)
print("saved:", book:save(), #rows .. " rows")

-- Read it back, so the model can see the workbook is genuinely numeric.
local check = xlsx.open(outpath)
local first = check:rows()[2]
print("verified:", check:sheets()[1], first and first[2] or "empty")
