# The data stays in /var/lib/parties: rpm knows no request to delete it.
if [ -d /run/systemd/system ]; then
    systemctl daemon-reload || :
fi
