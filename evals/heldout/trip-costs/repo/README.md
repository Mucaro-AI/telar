# trip

Keeps track of who paid what on a trip. The data is in `trip.json` in the current folder, or in the file
that `--file` names.

    node trip.js list                                  every expense
    node trip.js total                                 what the trip cost
    node trip.js add ana 12.50 "museum" --for ana,bo   add an expense

## The file

    {
      "people": ["ana", "bo", "chen"],
      "expenses": [
        {"what": "museum", "paid_by": "ana", "amount": "12.50", "for": ["ana", "bo"]}
      ]
    }

Without `for`, an expense is for everybody.
