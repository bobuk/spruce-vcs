require "json"
require "set"
require_relative "util"

module Tools
  class Box
    def initialize
      @v = 0
    end

    def get
      @v
    end

    def inc
      @v += 1
    end

    def self.build
      new
    end
  end
end

def helper
  1
end

def other
  Set.new
end

def third
  Util.go
end
