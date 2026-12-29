import { NextResponse, type NextRequest } from "next/server";

// The second name predates the Squid-CRM rename; the server accepts both.
const SESSION_COOKIES = ["squid-crm-session", "squid-session"];

export function proxy(request: NextRequest) {
  const { pathname } = request.nextUrl;
  const hasSession = SESSION_COOKIES.some((name) =>
    Boolean(request.cookies.get(name)?.value),
  );
  const isAuthPage = pathname === "/signin" || pathname === "/signup";

  if (pathname === "/") {
    return NextResponse.redirect(
      new URL(hasSession ? "/dashboard" : "/signin", request.url),
    );
  }

  // Signed in or not: the invitation may be for someone else, and web forms are public.
  if (pathname === "/invite" || pathname.startsWith("/f/")) {
    return NextResponse.next();
  }

  if (!hasSession && !isAuthPage) {
    const url = new URL("/signin", request.url);
    url.searchParams.set("next", pathname);
    return NextResponse.redirect(url);
  }

  if (hasSession && isAuthPage) {
    return NextResponse.redirect(new URL("/dashboard", request.url));
  }

  return NextResponse.next();
}

export const config = {
  matcher: ["/((?!api|_next/static|_next/image|favicon.ico|manifest.webmanifest|icon|apple-icon).*)"],
};
