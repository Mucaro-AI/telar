from gateway import handlers

ROUTES = {
    ("GET", "/account"): handlers.account,
    ("POST", "/transfer"): handlers.transfer,
    ("GET", "/search"): handlers.search,
    ("GET", "/statement"): handlers.statement,
    ("GET", "/rates"): handlers.rates,
}
