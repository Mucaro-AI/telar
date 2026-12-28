provider=ollama-anthropic model=llama3.1:latest turns=20 num_ctx=8192 max_tokens=256
| turn | prompt | cached | hit % | reuse of prev prompt % | output | TTFT ms | total ms | calls ok/bad | stop |
|---|---|---|---|---|---|---|---|---|---|
| 1 | 1346 | 1142 | 84.8 | - | 16 | 20170 | 20437 | 1/0 | tool_use |
| 2 | 1196 | 1142 | 95.5 | 84.8 | 25 | 6843 | 22742 | 0/0 | end_turn |
| 3 | 1431 | 1220 | 85.3 | 102.0 | 19 | 20511 | 20777 | 1/0 | tool_use |
| 4 | 1343 | 1225 | 91.2 | 85.6 | 23 | 9146 | 14953 | 0/0 | end_turn |
| 5 | 1567 | 1365 | 87.1 | 101.6 | 18 | 29377 | 29647 | 1/0 | tool_use |
| 6 | 1418 | 1370 | 96.6 | 87.4 | 23 | 4966 | 10804 | 0/0 | end_turn |
| 7 | 1648 | 1440 | 87.4 | 101.6 | 19 | 29977 | 30250 | 1/0 | tool_use |
| 8 | 1589 | 1445 | 90.9 | 87.7 | 121 | 11126 | 56770 | 0/0 | end_turn |
| 9 | 1921 | 1709 | 89.0 | 107.6 | 19 | 21633 | 21915 | 1/0 | tool_use |
| 10 | 1842 | 1714 | 93.1 | 89.2 | 106 | 19617 | 59324 | 0/0 | end_turn |
| 11 | 2154 | 1947 | 90.4 | 105.7 | 19 | 24953 | 25232 | 1/0 | tool_use |
| 12 | 2112 | 1952 | 92.4 | 90.6 | 53 | 13038 | 39648 | 0/0 | end_turn |
| 13 | 2381 | 2164 | 90.9 | 102.5 | 21 | 23522 | 23830 | 1/0 | tool_use |
| 14 | 2232 | 2169 | 97.2 | 91.1 | 21 | 25759 | 26057 | 1/0 | tool_use |
| 15 | 2328 | 2252 | 96.7 | 100.9 | 169 | 6723 | 72283 | 0/0 | end_turn |
| 16 | 2706 | 2496 | 92.2 | 107.2 | 20 | 34324 | 34650 | 1/0 | tool_use |
| 17 | 2612 | 2501 | 95.8 | 92.4 | 156 | 9664 | 84551 | 0/0 | end_turn |
| 18 | 2983 | 2767 | 92.8 | 105.9 | 23 | 26116 | 26464 | 1/0 | tool_use |
| 19 | 2850 | 2772 | 97.3 | 92.9 | 78 | 8309 | 44084 | 0/0 | end_turn |
| 20 | 3137 | 2927 | 93.3 | 102.7 | 18 | 34236 | 34594 | 1/0 | tool_use |

turns: 20
cache hit % (all turns, sum cached / sum prompt): 92.5
cache hit % (turns 2..N):                         92.7
prompt tokens total 40796 / cached 37719 / output 967
TTFT median ms: 20511
tool calls parsed: 11/11 (100%)
NAME               ID              SIZE      PROCESSOR    CONTEXT    RUNNER      UNTIL              
llama3.1:latest    46e0c10c039e    5.6 GB    100% CPU     4096       llamacpp    4 minutes from now    
