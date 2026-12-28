# jobs

Runs the nightly jobs of the shop. A schedule in `schedules/` lists the steps of one night:

    python3 -m jobs run schedules/nightly.json      run the steps, print what they report
    python3 -m jobs check schedules/nightly.json    only check that the schedule makes sense
    python3 -m jobs history data/history.txt        sum up a file with past runs

Steps read their data from `data/`.
