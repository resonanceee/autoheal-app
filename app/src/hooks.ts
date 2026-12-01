// The website demo may be opened as .../demo/index.html: that is the home page too.
export const reroute = ({ url }: { url: URL }) => (url.pathname.endsWith("/index.html") ? url.pathname.slice(0, -10) : undefined);
