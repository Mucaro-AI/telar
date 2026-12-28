# gateway

Passes requests from the public site on to the services behind it.

- `gateway/routes.py`: which handler answers which path
- `gateway/handlers.py`: the handlers; each one calls services through a `Client`
- `gateway/client.py`: calls a service, with time limits and retries
- `gateway/config.py`: reads `config/`
- `config/services.json`: how each service is called
- `config/<environment>.json`: what an environment changes
