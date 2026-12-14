local util = require("util")
local tbl = require("tbl")

local M = {}

function M.one()
  return 1
end

function M.three()
  return tbl.copy({})
end

return M
