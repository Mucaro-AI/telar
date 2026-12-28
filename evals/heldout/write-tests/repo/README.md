# limits

`Throttle` limits how often something may happen, for example how often a user may ask for a new password.

    throttle = Throttle(limit=3, window=60)
    if not throttle.allow(user_id):
        return too_many_requests(retry_after=throttle.retry_after(user_id))
