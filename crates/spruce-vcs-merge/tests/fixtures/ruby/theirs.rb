require "json"
require_relative "util"

module Tools
  class Box
    def initialize
      @v = 0
    end

    def get
      @v
    end

    def self.build
      new
    end
  end
end

def helper
  1
end

def third
  Util.go
end
