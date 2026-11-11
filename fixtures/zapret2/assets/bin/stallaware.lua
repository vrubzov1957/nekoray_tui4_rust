-- stallaware.lua — an idle watchdog for a flow that goes quiet without dying.
--
-- WHY THIS EXISTS
--
-- zapret-auto.lua ships `standard_failure_detector`, which counts *outgoing retransmissions*.
-- That is the right signal for a DPI that drops the ClientHello: nothing is ACKed, the kernel
-- retransmits, and the count climbs. It is the wrong signal for the rule we actually measured on
-- the transit path to 74.125.108.99: there the ClientHello IS delivered and ACKed (the capture
-- shows `ACK 518` coming back), and only the ServerHello is dropped on the way in. The client has
-- nothing unacknowledged, so it never retransmits, so `retrans` never fires, and the flow simply
-- sits there until the application gives up — 25 s in our measurements.
--
-- A timer is the only thing that can see that state, and the manual says so itself: "Timers can be
-- useful for handling unreplied packets."
--
-- WHAT CHANGED IN THIS VERSION (and why the first version was only half a detector)
--
-- v1 disarmed on the first `tls_server_hello` and never re-armed. That leaves a whole class of
-- failures uncovered: the handshake completes and then the *response* never arrives. It is not a
-- hypothetical class — re-reading 63 blocks of the MVP run, 9 of its 34 failures (26.5%) reached a
-- completed TLS handshake and then waited the full 8 s probe deadline, because the watchdog had
-- already been switched off by the very packet that proved the server was alive.
--
-- v2 is therefore an idle watchdog over the *start* of the flow, not a handshake watchdog:
--
--   * arm on the ClientHello;
--   * every inbound packet carrying a known payload *restarts* the countdown (the manual:
--     "If a timer with this name already exists, it is deleted and replaced. When replaced, the
--     countdown restarts");
--   * disarm permanently once `goal` bytes have come back — at that point the flow is delivering
--     and a later pause is the application's business, not ours.
--
-- The disarm threshold is not arbitrary: nfqws2's own auto-hostlist uses exactly this idea
-- (`--hostlist-auto-incoming-maxseq`, "treat tcp connection as successful if incoming relative
-- sequence exceedes this threshold", default 4096). We use a larger default because 4096 bytes is
-- reached *inside* the TLS handshake itself (TLS 1.3 certificate chain), so a 4096-byte goal would
-- disarm before the very stall we are trying to catch. 64 KiB is safely past the handshake and
-- inside the media.
--
-- WHAT IT DOES NOT DO
--
-- It does not and cannot make the client ask for a different host. The player is pinned to the
-- single `serverAbrStreamingUrl` in the page, and that name has exactly one A record (checked: every
-- `rrN---sn-*.googlevideo.com` in our runs resolves to one IPv4 address). What this buys is not a
-- different destination, it is a different *attempt*, cheaply — which matters because the same
-- address answers ~40-50% of the time.
--
-- USAGE
--
--   --lua-init=@/etc/zapret/stallaware.lua
--   --lua-desync=stall_arm:after_ms=3000:goal=65536     (outbound, payload tls_client_hello)
--   --lua-desync=stall_progress                         (inbound,  payload known)
--
-- Both directions must reach nfqws2, otherwise the progress half never runs and every healthy
-- connection is killed 3 s in. That is the single most important deployment constraint.
--
-- 3000 rather than 1800: measured as an interleaved pair in one window (detector off 15/20, 3000 ms
-- 16/20, off 12/20, 3000 ms 13/20), the 3000 ms budget cost nothing, while 1800 ms converted healthy
-- slow handshakes into failures. The budget only has to beat Chrome's 21 s patience, so there is no
-- reason to be tight.

-- One key per connection. The client's ephemeral port is stable across both directions, and the
-- client address disambiguates two clients behind the same proxy.
local function stall_key(dis)
	if not dis.tcp then return nil end
	local client_ip, client_port
	if dis.tcp.th_dport == 443 then
		-- outbound: client -> 443
		client_ip, client_port = dis_ipsrc(dis), dis.tcp.th_sport
	elseif dis.tcp.th_sport == 443 then
		-- inbound: 443 -> client
		client_ip, client_port = dis_ipdst(dis), dis.tcp.th_dport
	else
		return nil
	end
	if not client_ip or not client_port then return nil end
	return "stall_" .. ntop(client_ip) .. "_" .. client_port
end

-- Per-connection watchdog state. `stall_fire` needs the *outbound* packet so that reversing it
-- aims the RST at our own client; an inbound packet cannot be used for that, and the timer callback
-- receives no `desync`, so the packet has to be remembered here.
--
-- The count is kept by hand: `#S` on a table with string keys is not a length, it is whatever the
-- array part happens to hold, so it would always read 0 and the sweep would never run.
local S = {}
local armed_count = 0
local SWEEP_AT = 256

-- A connection that ends without firing and without reaching the goal (client gave up, RST from
-- the far side, conntrack timeout) would leave its entry behind. Rather than pretend that cannot
-- happen, sweep old entries when the table grows.
local function sweep(now_s)
	for k, st in pairs(S) do
		if now_s - st.ts > 120 then
			S[k] = nil
			armed_count = armed_count - 1
		end
	end
end

-- Arm on the ClientHello. `after_ms` is the silence budget: above a normal RTT (60-90 ms here),
-- far below the client's own patience (21 s in Chrome).
function stall_arm(ctx, desync)
	if not desync.dis.tcp or not desync.outgoing then return VERDICT_PASS end
	local key = stall_key(desync.dis)
	if not key then return VERDICT_PASS end
	-- A split ClientHello reaches us as several data packets, and a dropped one arrives again as a
	-- retransmission. Both must not restart the countdown: the deadline belongs to the first attempt.
	if S[key] then return VERDICT_PASS end
	local now_s = os.time()
	if now_s and armed_count > SWEEP_AT then sweep(now_s) end
	S[key] = {
		dis = deepcopy(desync.dis),
		opts = desync_opts(desync),
		got = 0,
		goal = tonumber(desync.arg.goal) or 65536,
		after = tonumber(desync.arg.after_ms) or 3000,
		ts = now_s or 0,
	}
	armed_count = armed_count + 1
	timer_set(key, "stall_fire", S[key].after, true, key)
	return VERDICT_PASS
end

-- Progress. A bare ACK is not proof of anything — the server ACKs the ClientHello even when its own
-- reply is being dropped — so this function never *counts* a packet it cannot measure; it only
-- counts payload bytes.
--
-- The inbound instance is deliberately `--payload=all`, not `known`. In TLS 1.3 everything after the
-- ServerHello is an encrypted record, which nfqws2 classifies as `unknown`; with `known` those
-- packets are invisible here, and that is not a cosmetic problem. `st.in_next` would then stay at
-- the end of the ServerHello while the client's RCV.NXT moved several kilobytes ahead, and the RST
-- would be stale again — measured as 5 of 5 `tls_no_hdr` failures still waiting the full 8 s while
-- every `no_tls` failure died at 3.1 s. `all` sees them, so the sequence stays current.
--
-- The same function is installed in both directions. Inbound bytes count towards the goal; outbound
-- payload does not, it only proves the flow is alive. That matters for the many small HTTP/2 flows
-- on these hosts: without it, a connection that finished a 10 KB API response would be reset three
-- seconds later while the browser was still holding it open for the next request. Outbound stays on
-- `known` because the client ACKs every second packet and there is nothing to learn from them.
function stall_progress(ctx, desync)
	if not desync.dis.tcp then return VERDICT_PASS end
	local key = stall_key(desync.dis)
	if not key then return VERDICT_PASS end
	local st = S[key]
	if not st then return VERDICT_PASS end
	st.ts = os.time() or st.ts
	local plen = desync.dis.payload and #desync.dis.payload or 0
	if not desync.outgoing then
		st.got = st.got + plen
		-- The sequence the client expects next, i.e. RCV.NXT on its side. The RST must carry
		-- exactly this, not the value from the ClientHello: `dis_reverse` swaps seq and ack, so a
		-- reversed ClientHello carries the sequence the client expected *at handshake time*. Once
		-- the client has received handshake bytes, that number is behind its window and RFC 5961
		-- makes it answer with a challenge ACK instead of resetting. That is precisely the failure
		-- this version exists to fix: the debug log shows `silent ... RST sent` and the client then
		-- waiting its own 8 s anyway.
		st.in_next = desync.dis.tcp.th_seq + plen
		if st.got >= st.goal then
			-- The flow is delivering. Stop watching it: a pause after 64 KiB is the application's
			-- business, and cutting it would be us breaking a working video.
			S[key] = nil
			armed_count = armed_count - 1
			timer_del(key)
			if ctx then instance_cutoff(ctx, false) end
			DLOG("stallaware: delivering, disarm " .. key .. " got=" .. tostring(st.got))
			return VERDICT_PASS
		end
	end
	-- Only real data restarts the countdown. A bare ACK proves the peer's stack is alive but not
	-- that anything is coming: the server ACKs the ClientHello even when its own reply is being
	-- dropped. Re-arming on those pushed one measured failure out to 7.07 s, because every ACK
	-- bought the server another 3 s of our patience. The sequence is still refreshed above, so
	-- seeing them is useful — it is acting on them that is not.
	if plen > 0 then
		timer_set(key, "stall_fire", st.after, true, key)
	end
	DLOG("stallaware: activity " .. key .. " dir=" .. (desync.outgoing and "out" or "in")
		.. " got=" .. tostring(st.got) .. " len=" .. tostring(plen)
		.. " l7=" .. tostring(desync.l7payload))
	return VERDICT_PASS
end

-- The flow went quiet. Reverse the stored outbound packet into an RST aimed at our own client,
-- exactly as standard_failure_detector does for a retransmitter, so the socket dies now rather
-- than at the application's timeout.
function stall_fire(name, data)
	local key = data
	local st = S[key]
	if not st then return end
	S[key] = nil
	armed_count = armed_count - 1
	local dis = st.dis
	dis.payload = nil
	dis_reverse(dis)
	-- After the swap th_seq holds the ClientHello's ack. Replace it with the byte the client is
	-- actually waiting for, or the client will drop the RST as out of window.
	if st.in_next then dis.tcp.th_seq = st.in_next end
	dis.tcp.th_flags = TH_RST
	dis.tcp.th_win = 64
	dis.tcp.options = nil
	rawsend_dissect_ipfrag(dis, st.opts)
	DLOG("stallaware: silent for " .. tostring(st.after) .. " ms after " .. tostring(st.got)
		.. " bytes, RST sent for " .. tostring(name) .. " seq=" .. tostring(st.in_next or "stale"))
end
