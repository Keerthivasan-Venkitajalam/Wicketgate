# The post

ai crawlers can take a number.

per-IP rate limits don't do much when the traffic comes from thousands of home connections, each making one or two requests with a normal browser user-agent. the limit never gets a chance to trigger.

wicketgate is a reverse proxy in Rust for self-hosted sites. it doesn't try to guess who's human. it measures what each page costs the server, and shares out the time there is.

when the server is under pressure, expensive pages take turns. people who are already reading go first, cheap pages stay open, and new visitors may wait a few seconds on a plain HTML page. no captcha, no javascript, no proof of work.

in the video: same site, same crawlers, same 36 seconds. 3 pages without it, 18 with it.

the benchmarks run the real release binary against a simulated site and a crawler swarm, over real TCP connections:

• at about 6x what the site can handle, a typical page went from 11.1s to 0.4s
• at about 40x, people gave up on 14% of pages instead of 63%
• at 6x, with every crawler keeping its cookies and waiting its turn, people still opened 51 pages instead of 16
• requests from 139,000 different client addresses, with memory peaking at 19 MB

what it doesn't do: the slowest 1 in 20 pages still take 10 to 12 seconds, and crawlers that wait still get in. it isn't a magic crawler blocker. if a login on the heavy pages or anubis already fixes it for you, use that.

it hasn't been on a busy public site yet, so it starts in observe mode. everything passes, and the dashboard shows who would have waited.

one binary of about 8 MB. no account, no external service.

try to break the simulation in your browser, every number links to its raw file:
https://keerthivasan-venkitajalam.github.io/Wicketgate/

code, method and the commands to run it all again:
https://github.com/Keerthivasan-Venkitajalam/Wicketgate

running something self-hosted and seeing this kind of traffic? feedback from real deployments is what it needs next.

voice: elevenlabs.io

#Rust #SelfHosting #OpenSource #CyberSecurity #Networking
