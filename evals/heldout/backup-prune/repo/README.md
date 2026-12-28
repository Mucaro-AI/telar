# backup

`dump.sh` runs every night from cron and writes one archive per database to the backup folder:

    /srv/backup/shop-20260309-0215.tar.gz
    /srv/backup/customer mails-20260309-0217.tar.gz

`prune.sh` runs after it and deletes what is too old:

    ./prune.sh /srv/backup

To keep an archive for good, put a lock next to it:

    touch "/srv/backup/shop-20260101-0215.tar.gz.lock"
