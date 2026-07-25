/** Fail-fast client-side URL validation. The backend also rejects non-http(s) URLs. */
export function isValidVideoUrl(rawValue: string): boolean {
  const value = rawValue.trim();
  if (!value) return false;
  try {
    const parsed = new URL(value);
    return parsed.protocol === "http:" || parsed.protocol === "https:";
  } catch {
    return false;
  }
}

/** Extracts a readable message from an unknown error, treating the cancellation sentinel specially. */
export function errorMessage(error: unknown): string {
  if (typeof error === "string") return error;
  if (error instanceof Error) return error.message;
  return String(error);
}
