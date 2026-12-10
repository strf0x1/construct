"""Service configuration validation."""


def required_vars() -> list[str]:
    return ["APP_ENV", "BILLING_API_KEY", "DATABASE_URL"]
