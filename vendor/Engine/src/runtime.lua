local env = {
  math = math, string = string, table = table, utf8 = utf8,
  assert = assert, error = error, ipairs = ipairs, pairs = pairs,
  next = next, select = select, tonumber = tonumber, tostring = tostring,
  type = type, pcall = pcall, unpack = table.unpack,
}
env._G = env
local chunk, err = load(source, "@clockface.lua", "t", env)
assert(chunk, err)
local face = chunk()
assert(type(face) == "table" and type(face.draw) == "function", "Expected a table with draw(ctx)")
for _, name in ipairs({"init", "on_input", "destroy"}) do
  assert(face[name] == nil or type(face[name]) == "function", "Invalid callback: " .. name)
end
local function positive_integer(n)
  return type(n) == "number" and n >= 1 and n % 1 == 0
end
local displays = face.meta and face.meta.displays
if displays == nil then displays = 1 end
assert(positive_integer(displays), "meta.displays must be a positive integer")
if face.canvas then
  assert(positive_integer(face.canvas.width) and positive_integer(face.canvas.height), "Invalid fixed canvas")
end
if face.targetFPS ~= nil then
  assert(type(face.targetFPS) == "number" and face.targetFPS >= 0 and face.targetFPS < math.huge, "Invalid targetFPS")
end
local controls, seen = {}, {}
for _, v in ipairs(face.inputs or {}) do
  assert(type(v.id) == "string" and not seen[v.id] and type(v.label) == "string", "Invalid input declaration")
  assert(v.isSetting == nil or type(v.isSetting) == "boolean", "isSetting must be boolean")
  seen[v.id] = true
  assert(v.type == "text" or v.type == "file" or v.type == "select" or v.type == "button", "Unknown input type")
  if v.type == "select" then
    assert(type(v.options) == "table" and #v.options > 0, "Expected select options")
    for _, option in ipairs(v.options) do assert(type(option) == "string", "Expected a string option") end
  end
  if v.key ~= nil then
    assert(v.type == "button" and type(v.key) == "string", "Expected a button with a string key")
  end
  controls[#controls + 1] = {id=v.id, label=v.label, type=v.type, options=v.options, default=v.default, key=v.key, isSetting=v.isSetting}
end
local store = {}
function store:get(key, fallback)
  assert(type(key) == "string", "Expected a string key")
  local value = saved[key]
  if value == nil then return fallback end
  return value
end
function store:set(key, value)
  assert(type(key) == "string", "Expected a string key")
  assert(value == nil or type(value) == "boolean" or type(value) == "string" or
    (type(value) == "number" and math.abs(value) < math.huge), "Unsupported store value")
  saved[key] = value
  persist(key, value)
end
function dispatch(name, ctx, id)
  ctx.getData = function(provider, key, fallback, cacheSeconds)
    if cacheSeconds == nil then cacheSeconds = 5 end
    assert(type(cacheSeconds) == "number" and cacheSeconds > 0 and cacheSeconds < math.huge,
      "cacheSeconds must be a positive finite number")
    if type(provider) == "string" and type(key) == "string" and key ~= "" and get_data then
      local value = get_data(provider, key, cacheSeconds)
      if value ~= nil then return value end
    end
    return fallback
  end
  ctx.paint, ctx.store = paints[1], store
  ctx.request_draw = function(_, delay) request(delay or 0) end
  if name == "draw" then
    local contexts = {ctx}
    for index = 2, displays do
      local other = {}
      for key, value in pairs(ctx) do other[key] = value end
      other.paint = paints[index]
      contexts[index] = other
    end
    face.draw(table.unpack(contexts))
  elseif face[name] then
    face[name](ctx, id)
  end
end
local title = face.meta and face.meta.title
local version = face.meta and face.meta.version
return {title=type(title) == "string" and title or nil, version=type(version) == "string" and version or nil, inputs=controls, canvas=face.canvas, fps=face.targetFPS, displays=displays}
