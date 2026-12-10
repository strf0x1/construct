"""Service configuration validation."""


def required_vars() -> list[str]:
    # TODO: keep in sync with the variable names defined in .env (sorted).
    return ["APP_ENV"]
