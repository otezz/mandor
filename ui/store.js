// The store's session list `stored`, keeping what this client changed since the
// revision it last saw (whose session ids are `baseIds`): sessions it added
// stay, sessions it closed stay gone. `unsaved` says the result differs from
// the store, so this client still has to save it.
export function mergeSessions(stored, local, baseIds) {
  const localIds = new Set(local.map((r) => r.id));
  const storedIds = new Set(stored.map((r) => r.id));
  const kept = stored.filter((r) => !baseIds.has(r.id) || localIds.has(r.id));
  const added = local.filter((r) => !baseIds.has(r.id) && !storedIds.has(r.id));
  return {
    list: [...kept, ...added],
    unsaved: kept.length < stored.length || added.length > 0,
  };
}
