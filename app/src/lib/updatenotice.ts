// The "Autoheal needs an update" notification for a user whose window stays in the tray (issue #60).

/** The version to notify about now, or null: only a required update, and once per version (`notified`: the last one
 *  notified or seen on the window's own Update required screen), so the same notice never comes back. */
export const updateNotice = (required: boolean, version: string, notified: string | null): string | null =>
  required && version && version !== notified ? version : null;
