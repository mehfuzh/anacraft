-- Credits for the CMO audit — the Claude-written half of `craft audit`.
--
-- The $2.99 plan includes CMO_MONTHLY_CREDITS (150 by default, set on the
-- function) per calendar month, UTC. One credit is one US cent of Claude at
-- list price, so the ledger is what the audits actually cost, not a count of
-- them: a small site's audit spends less than a big one's.
--
-- Written and read only by the `cmo` edge function with the service role. The
-- anon key the binary carries can neither see this table nor call these
-- functions — spending is something the function does after it has checked
-- who is asking, never something a client can claim.

create table if not exists public.cmo_spend (
  id         bigserial primary key,
  user_id    text        not null,
  email      text,
  credits    numeric(10, 2) not null check (credits >= 0),
  -- Claude's message id, so a support question about one audit is one lookup.
  ref        text,
  created_at timestamptz not null default now()
);

create index if not exists cmo_spend_user_month_idx
  on public.cmo_spend (user_id, created_at);

alter table public.cmo_spend enable row level security;
revoke all on public.cmo_spend from anon, authenticated;

-- What an account has spent since the start of this calendar month.
create or replace function public.cmo_spent(p_user_id text)
returns numeric
language sql
stable
security definer
set search_path = public
as $$
  select coalesce(sum(credits), 0)
    from public.cmo_spend
   where user_id = p_user_id
     and created_at >= date_trunc('month', now() at time zone 'utc') at time zone 'utc';
$$;

-- Record one audit's cost and answer the month's new total.
create or replace function public.cmo_charge(
  p_user_id text,
  p_email   text,
  p_credits numeric,
  p_ref     text
) returns numeric
language plpgsql
security definer
set search_path = public
as $$
begin
  insert into public.cmo_spend (user_id, email, credits, ref)
  values (p_user_id, p_email, greatest(p_credits, 0), p_ref);
  return public.cmo_spent(p_user_id);
end;
$$;

revoke all on function public.cmo_spent(text) from public, anon, authenticated;
revoke all on function public.cmo_charge(text, text, numeric, text) from public, anon, authenticated;
grant execute on function public.cmo_spent(text) to service_role;
grant execute on function public.cmo_charge(text, text, numeric, text) to service_role;
