from store import Store

PORT = 7421


def arrivals(store):
    return sorted(store.all(), key=lambda ship: ship["due"])


def main():
    store = Store("ships.db")
    print(f"listening on {PORT}, {len(arrivals(store))} ships due")


if __name__ == "__main__":
    main()
