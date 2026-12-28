provider=ollama-openai model=llama3.1:latest turns=20 num_ctx=8192 max_tokens=256
| turn | prompt | cached | hit % | reuse of prev prompt % | output | TTFT ms | total ms | calls ok/bad | stop |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 1346 | 0 | 0.0 | - | 16 | 111861 | 111861 | 1/0 | tool_calls |
| 2 | 1196 | 1142 | 95.5 | 84.8 | 25 | 5420 | 19509 | 0/0 | stop |
| 3 | 1431 | 1220 | 85.3 | 102.0 | 19 | 23016 | 23016 | 1/0 | tool_calls |
| 4 | 1343 | 1225 | 91.2 | 85.6 | 23 | 8997 | 14827 | 0/0 | stop |
| 5 | 1567 | 1365 | 87.1 | 101.6 | 18 | 29318 | 29318 | 1/0 | tool_calls |
| 6 | 1418 | 1370 | 96.6 | 87.4 | 23 | 4849 | 10659 | 0/0 | stop |
| 7 | 1648 | 1440 | 87.4 | 101.6 | 19 | 30850 | 30850 | 1/0 | tool_calls |
| 8 | 1589 | 1445 | 90.9 | 87.7 | 121 | 11052 | 55759 | 0/0 | stop |
| 9 | 1921 | 1709 | 89.0 | 107.6 | 19 | 21834 | 21835 | 1/0 | tool_calls |
| 10 | 1842 | 1714 | 93.1 | 89.2 | 106 | 9941 | 49419 | 0/0 | stop |
| 11 | 2154 | 1947 | 90.4 | 105.7 | 19 | 33243 | 33243 | 1/0 | tool_calls |
| 12 | 2112 | 1952 | 92.4 | 90.6 | 53 | 12839 | 39234 | 0/0 | stop |
| 13 | 2381 | 2164 | 90.9 | 102.5 | 21 | 24836 | 24836 | 1/0 | tool_calls |
| 14 | 2232 | 2169 | 97.2 | 91.1 | 21 | 14794 | 14794 | 1/0 | tool_calls |
| 15 | 2328 | 2252 | 96.7 | 100.9 | 169 | 15976 | 82037 | 0/0 | stop |
| 16 | 2706 | 2496 | 92.2 | 107.2 | 20 | 33015 | 33015 | 1/0 | tool_calls |
| 17 | 2612 | 2501 | 95.8 | 92.4 | 156 | 9546 | 86266 | 0/0 | stop |
| 18 | 2983 | 2767 | 92.8 | 105.9 | 23 | 25973 | 25973 | 1/0 | tool_calls |
| 19 | 2850 | 2772 | 97.3 | 92.9 | 78 | 7516 | 45140 | 0/0 | stop |
| 20 | 3137 | 2927 | 93.3 | 102.7 | 18 | 33996 | 33997 | 1/0 | tool_calls |

turns: 20
cache hit % (all turns, sum cached / sum prompt): 89.7
cache hit % (turns 2..N):                         92.7
prompt tokens total 40796 / cached 36577 / output 967
TTFT median ms: 21834
tool calls parsed: 11/11 (100%)
NAME               ID              SIZE      PROCESSOR    CONTEXT    RUNNER      UNTIL              
llama3.1:latest    46e0c10c039e    5.6 GB    100% CPU     4096       llamacpp    4 minutes from now    
