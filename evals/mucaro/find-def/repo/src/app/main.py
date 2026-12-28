from net.client import read_headers  # uses parse_header indirectly

print(read_headers(["Host: example.com"]))
