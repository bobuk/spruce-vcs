local util = require("util")
local str = require("str")
local tbl = require("tbl")

local M = {}

function M.one()
  return 1
end

M.two = function()
  return str.trim(" 2 ")
end

local function helper()
  return util.x
end

function M.three()
  return tbl.copy({})
end

return M
