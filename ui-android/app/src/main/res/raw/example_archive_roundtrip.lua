-- archive_roundtrip.lua — pack a folder and unpack it again.
-- usage: lua path=Scripts/archive_roundtrip.lua args={"Documents", "Documents/backup.zip", "Trash/backup"}
--
-- zip.pack archives every file under the folder (sub-folders keep their relative
-- paths), and h:extract writes the parts back into a workspace folder.
-- All three paths are required: the example never guesses a folder to pack into.

local source, archive, destination = arg[1], arg[2], arg[3]
if not (source and archive and destination) then
  print("usage: args={\"source folder\", \"archive path\", \"extract folder\"}")
  print("nothing is packed until all three arguments are given")
  return
end

if ws.exists(archive) then ws.delete(archive) end
local bundle = zip.pack(source, archive)
print("packed:", bundle:save(), #bundle:parts() .. " files")
print("extracted:", bundle:extract(destination), "files into", destination)
