-- UTF-8 JSON on stdin/stdout. Host supplies a verified TeX Live package path.
kpse.set_program_name("luatex")
require("lualibs")
-- Load citeproc only from the host-verified scripts directory, ahead of kpse.
local scripts = assert(arg[2])
table.insert(package.searchers, 1, function(name)
  if name == "citeproc" or name:match("^citeproc%-%w[%w%-]*$") then
    return assert(loadfile(scripts .. "/" .. name .. ".lua", "t"))
  end
end)
local csl = require("citeproc")
assert(csl.__VERSION__ == "0.3.0", "CSL_VERSION_MISMATCH")
local root = assert(arg[1])
local request = assert(utilities.json.tolua(io.read("*a")))
local function read(relative)
  local file = assert(io.open(root .. "/" .. relative, "rb"))
  local content = file:read("*a")
  file:close()
  return content
end
local styles = {apa=true, ieee=true, nature=true}
assert(styles[request.style], "CSL_STYLE_UNAVAILABLE")
local records, ids = {}, {}
for _, item in ipairs(request.items) do
  assert(not records[item.id])
  records[item.id] = item
  ids[#ids+1] = item.id
end
local sys = {
  retrieveItem = function(id) return assert(records[id]) end,
  retrieveLocale = function(lang)
    assert(lang == "en-US" or lang == request.locale, "CSL_LOCALE_UNAVAILABLE")
    return read("locales/csl-locales-" .. lang .. ".xml")
  end,
}
local processor = csl.new(sys, read("styles/" .. request.style .. ".csl"), request.locale, true)
processor:set_output_format("html")
processor:disable_linking()
-- Register the full first-cite order before resolving disambiguation.
processor:updateItems(ids)
local citations = {}
for i, cluster in ipairs(request.clusters) do
  citations[i] = {id=cluster.id, html=processor:makeCitationCluster(cluster.citationItems)}
end
local bib = processor:makeBibliography()
local entries = {}
for i, id in ipairs(bib[1].entry_ids) do
  entries[i] = {id=id, html=assert(bib[2][i])}
end
io.write(utilities.json.tojson({engine=csl.__VERSION__, locale=processor.lang,
  citations=citations, bibliography=entries}), "\n")
