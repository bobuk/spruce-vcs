Run the tests closest to a change, at most a tenth

scripts/test_changed.py picks the tests whose lines changed, the changed test files and modules, the test programs named like a changed file and two others by chance, and builds only their programs. --part 3 is a third, --part 1 runs every test. The CI on GitHub runs every test.

Co-Authored-By: Claude Opus 5.6 <noreply@anthropic.com>