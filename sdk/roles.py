"""The caller of each RPC, shared by all client generators and examples."""

PUBLIC = frozenset({"auth.register", "auth.login", "auth.login_external"})


def scope(operation):
    if operation in PUBLIC:
        return "public"
    namespace = operation.split(".", 1)[0]
    return namespace if namespace in ("admin", "server") else "player"
