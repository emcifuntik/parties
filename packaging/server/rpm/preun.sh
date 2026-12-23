# $1 is the number of versions that will be left: 0 is a removal.
if [ "$1" = 0 ] && [ -d /run/systemd/system ]; then
    systemctl disable --now parties-server.service || :
fi
