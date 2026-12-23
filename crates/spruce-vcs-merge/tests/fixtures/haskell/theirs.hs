module Cart where

import Data.List (sort)
import Data.Char (toUpper)

-- | The sum.
total :: [Int] -> Int
total [] = 0
total (a : rest) = a + total rest

two :: Int
two = 2

-- | The last one.
keep :: Int
keep = 9
