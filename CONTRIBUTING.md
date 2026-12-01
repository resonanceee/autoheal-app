# Contributing to Autoheal

Thanks for helping. Autoheal is licensed under the GNU AGPL v3 or later ([LICENSE](LICENSE)). Before your first
contribution is merged, please read the agreement below; signing off your commits (see "Sign-off") means you accept it.

## Contributor License Agreement

<!--
  DRAFT: TO BE REVIEWED BY A LAWYER before it is relied on. This text was written as a plain-language starting point;
  it is not legal advice, and it has not been checked against the law of any country.
-->

This agreement is between you (the contributor) and the owner of the Autoheal project (the "Owner").

1. **Your contribution.** A "contribution" is any code, documentation, translation, artwork or other material you
   submit to the Autoheal project, for example in a pull request, patch or issue.
2. **You keep your copyright.** You remain the owner of the copyright in your contribution. You may use it in any other
   way you like.
3. **Licence to the Owner.** You grant the Owner, and anyone the Owner passes these rights to, a perpetual, worldwide,
   non-exclusive, royalty-free, irrevocable licence to use, copy, modify, publish, distribute, sublicense and
   relicense your contribution, alone or as part of other works, under the GNU AGPL or under any other licence,
   including proprietary and commercial licences. This keeps it possible for the Owner to offer closed or commercial
   versions of Autoheal as well as the open one.
4. **Patents.** If you hold patents that your contribution would infringe, you grant the Owner and every recipient of
   Autoheal a perpetual, worldwide, royalty-free, irrevocable licence under those patents for your contribution as you
   submitted it, combined with Autoheal.
5. **You have the right to do this.** Your contribution is your own original work, or you have the right to submit it
   under this agreement (for example, your employer has agreed). If it includes someone else's work, you say so and
   name its licence, which must be compatible with the AGPL.
6. **No warranty.** You provide your contribution "as is", without warranties of any kind. You are not expected to
   provide support for it.
7. **The open version stays open.** Whatever else the Owner does under point 3, the version of your contribution that
   was published under the GNU AGPL stays available under the GNU AGPL.

## Sign-off

Add a sign-off line to every commit, with your real name and an email address you can be reached at:

    Signed-off-by: Your Name <you@example.com>

`git commit -s` adds it for you. The sign-off means you have read the agreement above and accept it for that commit.

## Trademarks

"Autoheal" and the "ah." logo are trademarks of the project owner. The AGPL covers the code, not the name or the logo.
You are free to fork Autoheal under the AGPL, but a fork you distribute must use a different name and logo. Saying
truthfully that it is "based on Autoheal" is fine.

## Dependencies

New dependencies must have a license compatible with the AGPL. `tools/licenses.sh` checks every Rust crate and
frontend package against the allow list in `deny.toml` and regenerates the third-party notices the app ships; run it
after changing dependencies and commit the result.
