#!/bin/sh
# The ssh of the tests, `core.sshCommand = sh ssh.sh FOLDER`: git@github.com:OWNER/PATH is FOLDER/PATH on this machine.
root=$1
for last; do :; done
service=${last%% *}
path=${last#*\'}
path=${path%\'*}
exec "$service" "$root/${path#*/}"
