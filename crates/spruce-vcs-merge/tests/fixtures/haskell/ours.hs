module Cart where

import Data.List (sort)
import Data.Maybe (fromMaybe)

-- | The sum.
total :: [Int] -> Int
total [] = 1
total (a : rest) = a + total rest

one :: Int
one = 1

-- | The last one.
keep :: Int
keep = 9
