from users.api import name_of
from users.store import get_usr

assert get_usr(1) == name_of(1)
print(name_of(1))
