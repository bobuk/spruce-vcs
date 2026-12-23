module Cart where

import Data.List (sort)

-- | The sum.
total :: [Int] -> Int
total [] = 0
total (a : rest) = a + total rest

-- | The last one.
keep :: Int
keep = 9
