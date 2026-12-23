import sqlite3


class Store:
    """Keeps ships in SQLite."""

    def __init__(self, path):
        self.db = sqlite3.connect(path)

    def all(self):
        rows = self.db.execute("select name, due from ships")
        return [{"name": name, "due": due} for name, due in rows]
