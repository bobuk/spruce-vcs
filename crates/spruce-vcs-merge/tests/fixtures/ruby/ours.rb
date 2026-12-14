require "json"
require "set"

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
  end
end

def helper
  1
end

def other
  Set.new
end
