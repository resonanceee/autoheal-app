/** A saved report's file name from its full path (lib.rs save_report), "/" or "\" separators. */
export const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;
