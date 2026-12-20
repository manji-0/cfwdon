import * as v from "valibot";
import { parseAccountRef } from "@/infrastructure/mastodon/parsers/account";

export const parseAccountList = v.array(parseAccountRef);
